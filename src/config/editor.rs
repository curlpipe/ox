/// Defines the Editor API for plug-ins to use
use crate::cli::VERSION;
#[cfg(not(target_os = "windows"))]
use crate::config::runner::RunCommand;
use crate::editor::{Editor, FileContainer, FileLayout};
use crate::error::OxError;
#[cfg(not(target_os = "windows"))]
use crate::pty::Pty;
use crate::ui::{Edge, Feedback};
use crate::{config, fatal_error, PLUGIN_BOOTSTRAP, PLUGIN_MANAGER, PLUGIN_NETWORKING, PLUGIN_RUN};
use kaolinite::utils::{get_absolute_path, get_cwd, get_file_ext, get_file_name};
use kaolinite::Loc;
use mlua::prelude::*;
use std::collections::HashMap;

use std::{fs, io, path::Path};

// Setup and diagnosis use the same file methods before an editor exists.
pub struct Worker;

impl LuaUserData for Worker {
    fn add_methods<M: LuaUserDataMethods<Self>>(methods: &mut M) {
        file_methods(methods);
    }
}

// These functions don't borrow the editor. Plugins can also use them while
// the editor is loading its configuration.
fn file_methods<T: LuaUserData, M: LuaUserDataMethods<T>>(methods: &mut M) {
    methods.add_function("file_exists", |_, (_, path): (LuaAnyUserData, String)| {
        Ok(Path::new(&path).is_file())
    });
    methods.add_function("is_directory", |_, (_, path): (LuaAnyUserData, String)| {
        Ok(Path::new(&path).is_dir())
    });
    methods.add_function("parent_path", |_, (_, path): (LuaAnyUserData, String)| {
        Ok(Path::new(&path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned()))
    });
    methods.add_function("create_path", |_, (owner, path): (LuaAnyUserData, String)| {
        if owner.is::<Editor>() {
            owner.borrow::<Editor>()?.check_destination(&path)?;
        }
        Ok(Editor::create_path(&path)?)
    });
    methods.add_function(
        "copy_file",
        |_, (owner, from, to): (LuaAnyUserData, String, String)| {
            if owner.is::<Editor>() {
                owner.borrow::<Editor>()?.check_destination(&to)?;
            }
            Ok(Editor::copy_file(&from, &to)?)
        },
    );
    methods.add_function(
        "read_file",
        |lua, (_, path): (LuaAnyUserData, String)| match fs::read(path) {
            Ok(data) => Ok(Some(lua.create_string(data)?)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        },
    );
    methods.add_function(
        "write_file",
        |_, (_, path, data): (LuaAnyUserData, String, LuaString)| {
            Ok(Editor::write_file(&path, &data.as_bytes())?)
        },
    );
}

// editor:open() keeps its original prompt. Plugins can supply a path and
// optionally pass false to leave focus in a sidebar after opening a file.
fn open(
    lua: &Lua,
    (owner, path, focus): (LuaAnyUserData, Option<String>, Option<bool>),
) -> LuaResult<()> {
    let mut editor = owner.borrow_mut::<Editor>()?;
    let path = match path {
        Some(path) => path,
        None => match editor.path_prompt() {
            Ok(path) => path,
            Err(OxError::Cancelled) => return Ok(()),
            Err(err) => return Err(LuaError::external(err)),
        },
    };
    if std::path::Path::new(&path).is_dir() {
        editor.open_project(&path).map_err(LuaError::external)?;
        drop(editor); // Listeners can call the editor themselves.
        config::project_opened(lua)?;
    } else if let Err(err) = editor.focus_file(&path) {
        editor.feedback = Feedback::Error(err.to_string());
    } else if focus.unwrap_or(true) {
        editor.splits.focus_editor();
    }
    Ok(())
}

impl LuaUserData for Editor {
    fn add_fields<F: LuaUserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("project_root", |_, editor| {
            editor.project_root().map_err(LuaError::external)
        });
        fields.add_field_method_set("project_root", |_, editor, path: String| {
            editor.open_project(&path).map_err(LuaError::external)
        });
        fields.add_field_method_get("ui", |_, _| Ok(crate::splits::Ui));
        fields.add_field_method_get("cursor", |_, editor| {
            if let Some(doc) = editor.try_doc() {
                let loc = doc.char_loc();
                Ok(Some(LuaLoc {
                    x: loc.x,
                    y: loc.y + 1,
                }))
            } else {
                Ok(None)
            }
        });
        fields.add_field_method_get("selection", |_, editor| {
            if let Some(doc) = editor.try_doc() {
                let loc = doc.selection_anchor();
                Ok(Some(LuaLoc {
                    x: loc.x,
                    y: loc.y + 1,
                }))
            } else {
                Ok(None)
            }
        });
        fields.add_field_method_get("document_name", |_, editor| {
            if let Some(doc) = editor.try_doc() {
                Ok(Some(doc.file_name.clone()))
            } else {
                Ok(None)
            }
        });
        fields.add_field_method_get("document_length", |_, editor| {
            if let Some(doc) = editor.try_doc() {
                Ok(Some(doc.len_lines()))
            } else {
                Ok(None)
            }
        });
        fields.add_field_method_get("version", |_, _| Ok(VERSION));
        fields.add_field_method_get("current_document_id", |_, editor| {
            Ok(editor.files.get_atom(&editor.ptr).map(|a| a.1))
        });
        fields.add_field_method_get("document_count", |_, editor| {
            Ok(editor.files.get_all(&editor.ptr).len())
        });
        fields.add_field_method_get("document_type", |_, editor| {
            Ok(editor
                .files
                .get(editor.ptr.clone())
                .unwrap_or(&FileContainer::default())
                .file_type
                .clone()
                .map_or("Unknown".to_string(), |ft| ft.name))
        });
        fields.add_field_method_get("file_name", |_, editor| {
            if let Some(doc) = editor.try_doc() {
                Ok(Some(get_file_name(
                    &doc.file_name.clone().unwrap_or_default(),
                )))
            } else {
                Ok(None)
            }
        });
        fields.add_field_method_get("file_extension", |_, editor| {
            if let Some(doc) = editor.try_doc() {
                Ok(Some(get_file_ext(
                    &doc.file_name.clone().unwrap_or_default(),
                )))
            } else {
                Ok(None)
            }
        });
        fields.add_field_method_get("file_path", |_, editor| {
            if let Some(doc) = editor.try_doc() {
                Ok(Some(get_absolute_path(
                    &doc.file_name.clone().unwrap_or_default(),
                )))
            } else {
                Ok(None)
            }
        });
        // Status-line plugins read this while the renderer holds the editor.
        fields.add_field_function_get("cwd", |_, _| Ok(get_cwd()));
        fields.add_field_method_get("config_path", |_, editor| Ok(editor.config_path.clone()));
        fields.add_field_method_get("macro_recording", |_, editor| {
            Ok(editor.macro_man.recording)
        });
        fields.add_field_method_get("macro_playing", |_, editor| Ok(editor.macro_man.playing));
    }

    #[allow(clippy::too_many_lines)]
    fn add_methods<M: LuaUserDataMethods<Self>>(methods: &mut M) {
        // Debugging and configuration
        methods.add_method_mut("panic", |_, _, msg: String| {
            fatal_error(&msg);
            Ok(())
        });
        // Reload the configuration file
        methods.add_method_mut("reset_terminal", |_, editor, ()| {
            let _ = editor.terminal.start();
            Ok(())
        });
        methods.add_method_mut("reload_config", |lua, editor, ()| {
            let path = editor.config_path.clone();
            if editor.load_config(&path, lua).is_some() {
                editor.feedback = Feedback::Error("Failed to reload config".to_string());
                return Ok(());
            }
            // Rebuild the listeners and restore the manager command after config resets commands.
            let result = lua.load(PLUGIN_RUN).exec();
            crate::handle_lua_error("plugins", result, &mut editor.feedback);
            editor.load_file_types(lua);
            lua.load(PLUGIN_MANAGER).exec()?;
            Ok(())
        });
        methods.add_method_mut("reload_plugins", |lua, editor, ()| {
            // Provide plug-in bootstrap
            let _ = lua.load(PLUGIN_BOOTSTRAP).exec();
            // Provide networking to plug-ins and configuration file
            let _ = lua.load(PLUGIN_NETWORKING).exec();
            // Reload the configuration file
            let path = editor.config_path.clone();
            if editor.load_config(&path, lua).is_some() {
                editor.feedback = Feedback::Error("Failed to reload config".to_string());
            }
            // Run plug-ins
            let _ = lua.load(PLUGIN_RUN).exec();
            editor.load_file_types(lua);
            // Attach plugin manager
            let _ = lua.load(PLUGIN_MANAGER).exec();
            Ok(())
        });
        // Display messages
        methods.add_method_mut("display_error", |_, editor, message: String| {
            editor.feedback = Feedback::Error(message);
            Ok(())
        });
        methods.add_method_mut("display_warning", |_, editor, message: String| {
            editor.feedback = Feedback::Warning(message);
            Ok(())
        });
        methods.add_method_mut("display_info", |_, editor, message: String| {
            editor.feedback = Feedback::Info(message);
            Ok(())
        });
        // Prompt the user
        methods.add_method_mut(
            "prompt",
            |_, editor, (question, nil_on_cancel): (String, Option<bool>)| {
                match editor.prompt(question) {
                    Ok(input) => Ok(Some(input)),
                    Err(OxError::Cancelled) if nil_on_cancel == Some(true) => Ok(None),
                    Err(_) => Ok(Some("error".to_string())),
                }
            },
        );
        // Edit commands (relative)
        methods.add_method_mut("insert", |_, editor, text: String| {
            editor.plugin_active = true;
            for ch in text.chars() {
                if let Err(err) = editor.character(ch) {
                    editor.feedback = Feedback::Error(err.to_string());
                }
            }
            editor.update_highlighter();
            editor.plugin_active = false;
            Ok(())
        });
        methods.add_method_mut("remove", |_, editor, ()| {
            editor.plugin_active = true;
            if let Err(err) = editor.backspace() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            editor.update_highlighter();
            editor.plugin_active = false;
            Ok(())
        });
        methods.add_method_mut("insert_line", |_, editor, ()| {
            editor.plugin_active = true;
            if let Err(err) = editor.enter() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            editor.update_highlighter();
            editor.plugin_active = false;
            Ok(())
        });
        methods.add_method_mut("remove_line", |_, editor, all: Option<bool>| {
            editor.plugin_active = true;
            if let Err(err) = editor.delete_lines(all.unwrap_or(false)) {
                editor.feedback = Feedback::Error(err.to_string());
            }
            editor.update_highlighter();
            editor.plugin_active = false;
            Ok(())
        });
        methods.add_method_mut("remove_word", |_, editor, ()| {
            let playing = editor.macro_man.playing;
            if let Some(doc) = editor.try_doc_mut() {
                if doc.info.read_only {
                    return Ok(());
                }
                let had_selection = !doc.is_selection_empty();
                let result = if playing { doc.delete_word_grouped() } else { doc.delete_word() };
                if let Err(error) = result {
                    editor.feedback = Feedback::Error(error.to_string());
                    return Ok(());
                }
                let y = doc.loc().y;
                if had_selection {
                    editor.reload_highlight();
                } else {
                    editor.update_highlighter();
                    editor.hl_edit(y);
                }
            }
            Ok(())
        });
        // Cursor moving
        methods.add_method_mut("move_to", |_, editor, (x, y): (usize, usize)| {
            if let Some(doc) = editor.try_doc_mut() {
                let y = y.saturating_sub(1);
                doc.move_to(&Loc { y, x });
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_up", |_, editor, ()| {
            editor.up();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("move_down", |_, editor, ()| {
            editor.down();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("move_left", |_, editor, ()| {
            editor.left();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("move_right", |_, editor, ()| {
            editor.right();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("move_home", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.move_home();
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_end", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.move_end();
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_page_up", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.move_page_up();
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_page_down", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.move_page_down();
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_top", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.move_top();
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_bottom", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.move_bottom();
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_previous_word", |_, editor, ()| {
            editor.prev_word();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("move_next_word", |_, editor, ()| {
            editor.next_word();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("cursor_snap", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.old_cursor = doc.loc().x;
            }
            Ok(())
        });
        methods.add_method_mut("move_line_up", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                let _ = doc.swap_line_up();
                let y = doc.loc().y;
                editor.hl_edit(y);
                editor.hl_edit(y + 1);
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("move_line_down", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                let _ = doc.swap_line_down();
                let y = doc.loc().y;
                editor.hl_edit(y.saturating_sub(1));
                editor.hl_edit(y);
                editor.update_highlighter();
            }
            Ok(())
        });
        // Cursor selection and clipboard
        methods.add_method_mut("select_up", |_, editor, ()| {
            editor.select_up();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("select_down", |_, editor, ()| {
            editor.select_down();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("select_left", |_, editor, ()| {
            editor.select_left();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("select_right", |_, editor, ()| {
            editor.select_right();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("select_all", |_, editor, ()| {
            editor.select_all();
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("select_to", |_, editor, (x, y): (usize, usize)| {
            if let Some(doc) = editor.try_doc_mut() {
                let y = y.saturating_sub(1);
                doc.select_to(&Loc { y, x });
                editor.update_highlighter();
            }
            Ok(())
        });
        methods.add_method_mut("clear_cursors", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.clear_cursors();
            }
            Ok(())
        });
        methods.add_method_mut("cancel_selection", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.cancel_selection();
            }
            Ok(())
        });
        methods.add_method_mut("cursor_to_viewport", |_, editor, ()| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.bring_cursor_in_viewport();
            }
            Ok(())
        });
        methods.add_method_mut("cut", |_, editor, ()| {
            editor.plugin_active = true;
            match editor.cut() {
                Ok(true) => editor.feedback = Feedback::Info("Text cut to clipboard".to_owned()),
                Ok(false) => (),
                Err(err) => editor.feedback = Feedback::Error(err.to_string()),
            }
            editor.plugin_active = false;
            Ok(())
        });
        methods.add_method_mut("copy", |_, editor, ()| {
            match editor.copy() {
                Ok(true) => editor.feedback = Feedback::Info("Text copied to clipboard".to_owned()),
                Ok(false) => (),
                Err(err) => editor.feedback = Feedback::Error(err.to_string()),
            }
            Ok(())
        });
        // Document editing
        methods.add_method_mut(
            "insert_at",
            |_, editor, (text, x, y): (String, usize, usize)| {
                if let Some(doc) = editor.try_doc() {
                    if y == 0 || (doc.out_of_range(x, y - 1).is_err()
                        && !(x == 0 && y - 1 == doc.len_lines())) {
                        editor.feedback = Feedback::Error("Insert position is out of range".into());
                        return Ok(());
                    }
                    editor.plugin_active = true;
                    let y = y.saturating_sub(1);
                    let location = editor.try_doc().unwrap().char_loc();
                    if let Some(doc) = editor.try_doc_mut() {
                        doc.move_to(&Loc { y, x });
                    }
                    for ch in text.chars() {
                        if let Err(err) = editor.character(ch) {
                            editor.feedback = Feedback::Error(err.to_string());
                        }
                    }
                    if let Some(doc) = editor.try_doc_mut() {
                        doc.move_to(&location);
                    }
                    editor.update_highlighter();
                    editor.plugin_active = false;
                }
                Ok(())
            },
        );
        methods.add_method_mut("remove_at", |_, editor, (x, y): (usize, usize)| {
            if let Some(doc) = editor.try_doc() {
                if y == 0 || doc.out_of_range(x, y - 1).is_err() {
                    editor.feedback = Feedback::Error("Remove position is out of range".into());
                    return Ok(());
                }
                editor.plugin_active = true;
                let y = y.saturating_sub(1);
                let location = editor.try_doc().unwrap().char_loc();
                if let Some(doc) = editor.try_doc_mut() {
                    doc.move_to(&Loc { y, x });
                }
                if let Err(err) = editor.delete() {
                    editor.feedback = Feedback::Error(err.to_string());
                }
                if let Some(doc) = editor.try_doc_mut() {
                    doc.move_to(&location);
                }
                editor.update_highlighter();
                editor.plugin_active = false;
            }
            Ok(())
        });
        methods.add_method_mut("insert_line_at", |_, editor, (text, y): (String, usize)| {
            if let Some(doc) = editor.try_doc() {
                if y == 0 || y - 1 > doc.len_lines() {
                    editor.feedback = Feedback::Error("Insert row is out of range".into());
                    return Ok(());
                }
                editor.plugin_active = true;
                let y = y.saturating_sub(1);
                let location = editor.try_doc().unwrap().char_loc();
                if let Some(doc) = editor.try_doc_mut() {
                    if y < doc.len_lines() {
                        doc.move_to_y(y);
                        doc.move_home();
                        if let Err(err) = editor.enter() {
                            editor.feedback = Feedback::Error(err.to_string());
                        }
                        editor.up();
                    } else {
                        doc.move_bottom();
                        if let Err(err) = editor.enter() {
                            editor.feedback = Feedback::Error(err.to_string());
                        }
                    }
                    for ch in text.chars() {
                        if let Err(err) = editor.character(ch) {
                            editor.feedback = Feedback::Error(err.to_string());
                        }
                    }
                }
                editor.try_doc_mut().unwrap().move_to(&location);
                editor.update_highlighter();
                editor.plugin_active = false;
            }
            Ok(())
        });
        methods.add_method_mut("remove_line_at", |_, editor, y: usize| {
            if let Some(doc) = editor.try_doc() {
                if y == 0 || y - 1 >= doc.len_lines() {
                    editor.feedback = Feedback::Error("Remove row is out of range".into());
                    return Ok(());
                }
                editor.plugin_active = true;
                let y = y.saturating_sub(1);
                let location = editor.try_doc().unwrap().char_loc();
                editor.try_doc_mut().unwrap().move_to_y(y);
                if let Err(err) = editor.delete_lines(false) {
                    editor.feedback = Feedback::Error(err.to_string());
                }
                editor.try_doc_mut().unwrap().move_to(&location);
                editor.update_highlighter();
                editor.plugin_active = false;
            }
            Ok(())
        });
        methods.add_method("get", |_, editor, ()| {
            if let Some(doc) = editor.try_doc() {
                let cached = doc.lines.len();
                let remaining = doc.len_lines().saturating_sub(cached);
                if remaining == 0 {
                    return Ok(Some(doc.lines.join("\n")));
                }
                // Match the LF-joined text without filling the line and width caches.
                let mut contents = String::with_capacity(doc.file.len_bytes());
                for (index, line) in doc.lines.iter().enumerate() {
                    if index != 0 {
                        contents.push('\n');
                    }
                    contents.push_str(line);
                }
                for (index, line) in (cached..).zip(doc.file.lines_at(cached)).take(remaining) {
                    if index != 0 {
                        contents.push('\n');
                    }
                    let text = std::borrow::Cow::from(line);
                    contents.push_str(kaolinite::utils::split_line_ending(&text).0);
                }
                Ok(Some(contents))
            } else {
                Ok(None)
            }
        });
        methods.add_method("get_character", |_, editor, ()| {
            if let Some(doc) = editor.try_doc() {
                let loc = doc.char_loc();
                let ch = doc
                    .line(loc.y)
                    .unwrap_or_default()
                    .chars()
                    .nth(loc.x)
                    .map(|ch| ch.to_string())
                    .unwrap_or_default();
                Ok(Some(ch))
            } else {
                Ok(None)
            }
        });
        methods.add_method("is_word_character", |_, _, text: String| {
            static WORD_CHARACTER: std::sync::LazyLock<regex::Regex> =
                std::sync::LazyLock::new(|| {
                    regex::Regex::new(r"^[\p{Alphabetic}\p{Mark}\p{Number}_]$")
                        .expect("valid word-character regex")
                });
            Ok(WORD_CHARACTER.is_match(&text))
        });
        methods.add_method("get_character_at", |_, editor, (x, y): (usize, usize)| {
            if let Some(doc) = editor.try_doc() {
                let y = y.saturating_sub(1);
                let ch = doc
                    .read_line(y)
                    .unwrap_or_default()
                    .chars()
                    .nth(x)
                    .map_or_else(String::new, |ch| ch.to_string());
                Ok(Some(ch))
            } else {
                Ok(None)
            }
        });
        methods.add_method("get_line", |_, editor, ()| {
            if let Some(doc) = editor.try_doc() {
                let loc = doc.char_loc();
                let line = doc.line(loc.y).unwrap_or_default();
                Ok(Some(line))
            } else {
                Ok(None)
            }
        });
        methods.add_method("get_line_at", |_, editor, y: usize| {
            if let Some(doc) = editor.try_doc() {
                let y = y.saturating_sub(1);
                let line = doc.read_line(y).unwrap_or_default().into_owned();
                Ok(Some(line))
            } else {
                Ok(None)
            }
        });
        // Files and projects
        file_methods(methods);
        methods.add_function("open", open);

        // Ox 0.8.0 configurations call this from their Ctrl+Space binding.
        methods.add_function("toggle_file_tree", |lua, _: LuaAnyUserData| {
            let tree: LuaTable = lua.globals().get("file_tree")?;
            if let Some(toggle) = tree.get::<Option<LuaFunction>>("toggle")? {
                toggle.call::<()>(())?;
            }
            Ok(())
        });

        methods.add_method_mut(
            "read_dir",
            |lua, editor, (path, icons): (String, Option<bool>)| {
                // Resolve the directory once, without opening each entry to read its modeline.
                let mut open = HashMap::new();
                if icons.unwrap_or(false) && let Some(dir) = get_absolute_path(&path) {
                    editor.files.for_each_file_mut(&mut |file| {
                        if let (Some(name), Some(kind)) = (&file.doc.file_name, &file.file_type)
                            && Path::new(name).parent() == Some(Path::new(&dir))
                        {
                            open.insert(get_file_name(name).unwrap_or_default(), kind.clone());
                        }
                    });
                }
                let document = config!(editor.config, document);
                let entries = lua.create_table()?;
                for entry in fs::read_dir(path)?.flatten() {
                    let path = entry.path();
                    let Some(name) = path.to_str() else { continue };
                    let row = lua.create_table()?;
                    row.set("path", name)?;
                    row.set("name", entry.file_name().to_string_lossy().as_ref())?;
                    let dir = path.is_dir();
                    row.set("dir", dir)?;
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        row.set("hidden", entry.metadata().is_ok_and(|m| m.file_attributes() & 2 != 0))?;
                    }
                    if !dir
                        && icons.unwrap_or(false)
                        && let Some(kind) = open.remove(entry.file_name().to_string_lossy().as_ref())
                            .or_else(|| document.file_types.identify_from_path(name))
                    {
                        row.set("icon", kind.icon)?;
                        row.set("color", kind.color)?;
                    }
                    entries.push(row)?;
                }
                Ok(entries)
            },
        );
        methods.add_method("has_unsaved_changes", |_, editor, path: String| {
            let Some((pane, index)) = editor.files.find_document(&path) else {
                return Ok(false);
            };
            Ok(!editor.files.get_all(pane)[index].doc.is_saved())
        });
        methods.add_method_mut("move_path", |_, editor, (from, to): (String, String)| {
            editor.move_path(&from, &to).map_err(LuaError::external)
        });
        methods.add_method_mut("delete_file", |_, editor, path: String| {
            match editor.delete_file(&path) {
                Err(OxError::Cancelled) => Ok(false),
                result => result.map_err(LuaError::external),
            }
        });
        methods.add_method_mut("path_prompt", |_, editor, ()| match editor.path_prompt() {
            Ok(path) => Ok(Some(path)),
            Err(OxError::Cancelled) => Ok(None),
            Err(err) => Err(LuaError::external(err)),
        });
        methods.add_function("absolute_path", |_, (_, path): (LuaAnyUserData, String)| {
            Ok(get_absolute_path(&path).or_else(|| {
                std::path::absolute(path).ok().map(|path| path.to_string_lossy().into_owned())
            }))
        });
        // Document management
        methods.add_method_mut("previous_tab", |_, editor, ()| {
            editor.prev();
            Ok(())
        });
        methods.add_method_mut("next_tab", |_, editor, ()| {
            editor.next();
            Ok(())
        });
        methods.add_method_mut("move_to_document", |_, editor, id: usize| {
            editor.files.move_to(editor.ptr.clone(), id);
            Ok(())
        });
        methods.add_method_mut("new", |_, editor, ()| {
            if let Err(err) = editor.new_document() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            Ok(())
        });
        methods.add_method_mut("save", |_, editor, ()| {
            if let Err(err) = editor.save() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            Ok(())
        });
        methods.add_method_mut("save_as", |_, editor, ()| {
            if let Err(err) = editor.save_as() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            Ok(())
        });
        methods.add_method_mut("save_all", |_, editor, ()| {
            if let Err(err) = editor.save_all() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            Ok(())
        });
        methods.add_method_mut("quit", |_, editor, ()| {
            if let Err(err) = editor.quit() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            Ok(())
        });
        methods.add_method_mut("undo", |_, editor, ()| {
            if let Err(err) = editor.undo() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("redo", |_, editor, ()| {
            if let Err(err) = editor.redo() {
                editor.feedback = Feedback::Error(err.to_string());
            }
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("commit", |_, editor, ()| {
            if editor.macro_man.playing { return Ok(()); }
            if let Some(doc) = editor.try_doc_mut() {
                doc.commit();
            }
            Ok(())
        });
        // Files and terminals share placement and focus. Only pane creation differs.
        for (name, edge) in Edge::ALL {
            methods.add_method_mut(format!("focus_split_{name}"), move |_, editor, ()| {
                editor.navigate_split(edge);
                Ok(())
            });
            methods.add_method_mut(format!("open_split_{name}"), move |_, editor, file: String| {
                let fc = match editor.open_fc(&file, false) {
                    Ok(fc) => fc,
                    Err(err) => {
                        editor.feedback = Feedback::Error(err.to_string());
                        return Ok(false);
                    }
                };
                editor.open_pane(edge, FileLayout::Atom(vec![fc], 0));
                editor.update_cwd();
                Ok(true)
            });
            #[cfg(not(target_os = "windows"))]
            methods.add_method_mut(format!("open_terminal_{name}"), move |_, editor, cmd: Option<String>| {
                let shell = config!(editor.config, terminal).shell;
                let Ok(term) = Pty::new(shell) else { return Ok(false) };
                if let Some(cmd) = cmd {
                    term.lock().unwrap().silent_run_command(&format!("{cmd}\n"))?;
                }
                editor.open_pane(edge, FileLayout::Terminal(term));
                Ok(true)
            });
        }
        for (name, sign) in [("grow_split", 1.0), ("shrink_split", -1.0)] {
            methods.add_method_mut(name, move |_, editor, (amount, axis): (f64, String)| {
                if !amount.is_finite() || amount <= 0.0 || !matches!(axis.as_str(), "width" | "height") {
                    editor.feedback = Feedback::Error("Invalid split size or axis".into());
                } else if !editor.files.resize(&editor.ptr, axis == "width", amount * sign) {
                    editor.feedback = Feedback::Error("Cannot resize this split by that amount".into());
                }
                Ok(())
            });
        }
        // Searching and replacing
        methods.add_method_mut("project_search", |lua, editor, ()| {
            match editor.project_search(lua) {
                Ok(()) => (),
                Err(OxError::Cancelled) => editor.feedback = Feedback::None,
                Err(err) => editor.feedback = Feedback::Error(err.to_string()),
            }
            editor.needs_rerender = true;
            Ok(())
        });
        methods.add_method_mut("search", |lua, editor, ()| {
            if let Err(err) = editor.search(lua) {
                editor.feedback = Feedback::Error(err.to_string());
            }
            editor.update_highlighter();
            editor.needs_rerender = true;
            let _ = editor.render(lua);
            Ok(())
        });
        methods.add_method_mut("replace", |lua, editor, ()| {
            if let Err(err) = editor.replace(lua) {
                editor.feedback = Feedback::Error(err.to_string());
            }
            editor.update_highlighter();
            editor.needs_rerender = true;
            let _ = editor.render(lua);
            Ok(())
        });
        methods.add_method_mut("move_next_match", |_, editor, query: String| {
            editor.next_match(&query, 1);
            if let Some(doc) = editor.try_doc_mut() {
                doc.cancel_selection();
            }
            editor.update_highlighter();
            Ok(())
        });
        methods.add_method_mut("move_previous_match", |_, editor, query: String| {
            editor.prev_match(&query);
            if let Some(doc) = editor.try_doc_mut() {
                doc.cancel_selection();
            }
            editor.update_highlighter();
            Ok(())
        });
        // Document state modification
        methods.add_method_mut("set_read_only", |_, editor, status: bool| {
            if let Some(doc) = editor.try_doc_mut() {
                doc.info.read_only = status;
            }
            Ok(())
        });
        methods.add_method_mut("set_file_type", |_, editor, name: String| {
            if let Some(file) = editor.files.get_mut(&editor.ptr) {
                let doc = config!(editor.config, document);
                if let Some(file_type) = doc.file_types.get_name(&name) {
                    file.file_type = Some(file_type);
                    file.explicit_type = true;
                    file.reset_highlighter(&editor.config);
                } else {
                    editor.feedback = Feedback::Error(format!("Invalid file type: {name}"));
                }
            }
            Ok(())
        });
        // Rerendering
        methods.add_method_mut("rerender", |lua, editor, ()| {
            // Force a re-render
            editor.needs_rerender = true;
            // If you can't render the editor, you're pretty much done for anyway
            let _ = editor.render(lua);
            Ok(())
        });
        methods.add_method_mut("rerender_feedback_line", |lua, editor, ()| {
            // Force a re-render
            editor.needs_rerender = true;
            // If you can't render the editor, you're pretty much done for anyway
            let _ = editor.render(lua);
            Ok(())
        });
        methods.add_method_mut("rerender_status_line", |lua, editor, ()| {
            // Force a re-render
            editor.needs_rerender = true;
            // If you can't render the editor, you're pretty much done for anyway
            let _ = editor.render(lua);
            Ok(())
        });
        #[cfg(not(target_os = "windows"))]
        methods.add_method_mut("run_file", |lua, editor, ()| {
            if let Some(doc) = editor.try_doc() {
                // Get file type
                let kind = editor
                    .files
                    .get(editor.ptr.clone())
                    .unwrap_or(&FileContainer::default())
                    .file_type
                    .clone()
                    .map_or("Unknown".to_string(), |ft| ft.name);
                // Get the file path
                let file_path = get_absolute_path(&doc.file_name.clone().unwrap_or_default());
                // If the file path is valid...
                if let Some(path) = file_path {
                    // ...and we know how to run the file...
                    let runcmds = lua.globals().get::<HashMap<String, RunCommand>>("runner")?;
                    if let Some(cmds) = runcmds.get(&kind) {
                        let RunCommand { compile, run } = cmds;
                        // ...open a terminal...
                        let shell = config!(editor.config, terminal).shell;
                        if let Ok(term) = Pty::new(shell) {
                            editor.open_pane(Edge::Right, FileLayout::Terminal(term));
                            let _ = editor.render(lua);
                            // ...then compile and run the code
                            if let Some(FileLayout::Terminal(term)) =
                                editor.files.get_raw(&editor.ptr)
                            {
                                if let Some(compile_cmd) = compile {
                                    let compile_cmd = compile_cmd.replace("{file_path}", &path);
                                    term.lock()
                                        .unwrap()
                                        .run_command(&format!("{compile_cmd}\n"))?;
                                }
                                if let Some(run_cmd) = run {
                                    let run_cmd = run_cmd.replace("{file_path}", &path);
                                    term.lock().unwrap().run_command(&format!("{run_cmd}\n"))?;
                                }
                            }
                        }
                    }
                }
            }
            Ok(())
        });
        // Miscellaneous
        methods.add_method_mut("open_command_line", |_, editor, ()| {
            match editor.prompt("Command") {
                Ok(command) => {
                    editor.command = Some(command);
                }
                Err(err) => {
                    editor.feedback = Feedback::Error(err.to_string());
                }
            }
            Ok(())
        });
        // Macro
        methods.add_method_mut("macro_record_start", |_, editor, ()| {
            let started = !editor.macro_man.recording && !editor.macro_man.playing;
            editor.macro_man.record();
            if !started {
                let state = if editor.macro_man.recording { "recording" } else { "playing" };
                editor.feedback = Feedback::Warning(format!("A macro is already {state}"));
            }
            Ok(started)
        });
        methods.add_method_mut("macro_record_stop", |_, editor, ()| {
            editor.macro_man.finish();
            Ok(())
        });
        methods.add_method_mut("macro_play", |_, editor, times: usize| {
            if editor.macro_man.play(times) {
                if let Some(doc) = editor.try_doc_mut() {
                    doc.commit();
                }
            }
            Ok(())
        });
    }
}

/// For representing a cursor location object within lua
pub struct LuaLoc {
    x: usize,
    y: usize,
}

impl IntoLua for LuaLoc {
    /// Convert this rust struct so the plug-in and configuration system can use it
    fn into_lua(self, lua: &Lua) -> std::result::Result<LuaValue, LuaError> {
        let table = lua.create_table()?;
        table.set("x", self.x)?;
        table.set("y", self.y)?;
        Ok(LuaValue::Table(table))
    }
}
