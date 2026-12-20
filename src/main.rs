#![warn(clippy::all, clippy::pedantic)]

mod cli;
mod config;
mod console_input;
mod diagnose;
mod editor;
mod error;
mod events;
mod splits;
#[cfg(not(target_os = "windows"))]
mod pty;
mod ui;

use cli::CommandLineInterface;
use config::{
    get_listeners, key_to_string, run_key, Config, PLUGIN_BOOTSTRAP,
    PLUGIN_MANAGER, PLUGIN_NETWORKING, PLUGIN_RUN,
};
use crossterm::event::{Event as CEvent, KeyEvent, KeyEventKind};
use editor::Editor;
use error::{OxError, Result};
use events::process_input;
use kaolinite::event::Error as KError;
use kaolinite::searching::Searcher;
use kaolinite::utils::{file_or_dir, get_cwd};
use mlua::Error::{RuntimeError, SyntaxError};
use mlua::{AnyUserData, Lua};
use std::io::ErrorKind;
use std::result::Result as RResult;
use ui::{fatal_error, Feedback};

/// Get editor helper macro
#[macro_export]
macro_rules! ged {
    ($editor:expr) => {
        $editor.borrow::<Editor>().unwrap()
    };
    (mut $editor:expr) => {
        $editor.borrow_mut::<Editor>().unwrap()
    };
}

/// Entry point - grabs command line arguments and runs the editor
fn main() {
    // Interact with user to find out what they want to do
    let cli = CommandLineInterface::new().unwrap_or_else(|err| {
        eprintln!("ox: {err}");
        std::process::exit(2);
    });

    // Handle help and version options
    cli.basic_options();
    let stdin = if cli.flags.config_assist {
        None
    } else {
        cli::get_stdin().unwrap_or_else(|err| {
            eprintln!("ox: Could not read stdin: {err}");
            std::process::exit(1);
        })
    };

    // Activate configuration assistant if applicable
    let mut user_config = Config::get_user_provided_config(&cli.config_path);
    let no_config = user_config.is_none();
    if (no_config && stdin.is_none()) || cli.flags.config_assist {
        match config::assistant::run(&cli.config_path, user_config.as_deref()) {
            Ok(config::assistant::Outcome::Exit) => return,
            Ok(config::assistant::Outcome::StartEditor) => (),
            Err(err) => {
                eprintln!("Ox setup failed: {err}");
                std::process::exit(1);
            }
        }
        user_config = Config::get_user_provided_config(&cli.config_path);
    }

    // Run the editor
    let result = run(&cli, user_config, stdin);
    if let Err(err) = result {
        panic!("{err:?}");
    }
}
/// Run the editor
#[allow(clippy::too_many_lines)]
fn run(cli: &CommandLineInterface, user_config: Option<String>, stdin: Option<String>) -> Result<()> {
    // Create lua interpreter
    let lua = Lua::new();

    let editor = lua.create_userdata(Editor::new(&lua)?)?;
    lua.globals().set("editor", editor.clone())?;
    lua.load(PLUGIN_BOOTSTRAP).exec()?;
    handle_lua_error("", lua.load(PLUGIN_NETWORKING).exec(), &mut ged!(mut &editor).feedback);

    // Load config and initialise
    let result =
        ged!(mut &editor).apply_config(&cli.config_path, user_config.as_deref(), &lua);
    drop(user_config);
    if let Some(err) = result {
        // Handle error if available
        handle_lua_error("configuration", Err(err), &mut ged!(mut &editor).feedback);
    };

    // Run plug-ins
    handle_lua_error(
        "",
        lua.load(PLUGIN_RUN).exec(),
        &mut ged!(mut &editor).feedback,
    );

    // Ensure focus is on the initial atom
    let init_atom = ged!(&editor).files.empty_atom();
    if let Some(init_atom) = init_atom {
        ged!(mut &editor).ptr = init_atom;
    }

    // Load in the file types
    ged!(mut &editor).load_file_types(&lua);
    // Open files user has asked to open
    let cwd = get_cwd().unwrap_or(".".to_string());
    let (folders, files): (Vec<_>, Vec<_>) = cli.to_open.iter()
        .partition(|path| file_or_dir(path) == "directory");
    if folders.len() > 1 {
        fatal_error("Open one project folder at a time");
    }
    for file in files {
        // Reset cwd
        let _ = std::env::set_current_dir(&cwd);
        // Open the file
        let result = ged!(mut &editor).open_or_new(file.clone());
        handle_file_opening(&editor, result, file);
        // Move the pointer to the file we just created
        ged!(mut &editor).next();
    }
    let scratch = ged!(&editor).files.len() == 0 && stdin.is_none();
    initialise_buffers(&mut ged!(mut &editor), cli, stdin)?;
    if let Some(folder) = folders.first() {
        let path = std::path::Path::new(&cwd).join(folder);
        let mut holder = ged!(mut &editor);
        if scratch && let Some(doc) = holder.try_doc_mut() {
            doc.mark_saved();
        }
        holder.open_project(&path.to_string_lossy())?;
        drop(holder);
        let result = config::project_opened(&lua);
        handle_lua_error("project_open", result, &mut ged!(mut &editor).feedback);
    }

    // Add in the plugin manager
    handle_lua_error(
        "",
        lua.load(PLUGIN_MANAGER).exec(),
        &mut ged!(mut &editor).feedback,
    );

    // Run the editor and handle errors if applicable
    ged!(&editor).update_cwd();
    ged!(mut &editor).init()?;
    while ged!(&editor).active {
        process_input(&editor, &lua)?;
    }

    // Run any plugin cleanup operations
    let result = run_key(&lua, "exit", false).map(|_| ());
    handle_lua_error("exit", result, &mut ged!(mut &editor).feedback);

    ged!(mut &editor).terminal.end()?;
    Ok(())
}

fn handle_event(editor: &AnyUserData, event: &CEvent, lua: &Lua) -> Result<()> {
    // Clear screen of temporary items (expect on resize event)
    if !matches!(event, CEvent::Resize(_, _)) {
        ged!(mut &editor).greet = false;
        ged!(mut &editor).feedback = Feedback::None;
    }

    // Handle plug-in before key press mappings
    if let CEvent::Key(key) = event {
        let key_str = key_to_string(key.modifiers, key.code);
        let result = run_key(lua, &key_str, true).map(|_| ());
        handle_lua_error(&key_str, result, &mut ged!(mut &editor).feedback);
    }

    // Handle paste event (before event)
    if let CEvent::Paste(paste_text) = event {
        let listeners = get_listeners("before:paste", lua)?;
        for listener in listeners {
            handle_lua_error(
                "paste",
                listener.call(paste_text.clone()),
                &mut ged!(mut &editor).feedback,
            );
        }
    }

    // Actually handle editor event (errors included)
    let event_result = ged!(mut &editor).handle_event(lua, event.clone());
    if let Err(err) = event_result {
        // Nicely display error to user
        match err {
            OxError::Lua(err) => {
                handle_lua_error("event", Err(err), &mut ged!(mut &editor).feedback);
            }
            OxError::AlreadyOpen { file } => {
                ged!(mut &editor).feedback =
                    Feedback::Error(format!("File '{file}' is already open"));
            }
            _ => ged!(mut &editor).feedback = Feedback::Error(format!("{err:?}")),
        }
    }

    // Handle paste event (after event)
    if let CEvent::Paste(paste_text) = event {
        let listeners = get_listeners("paste", lua)?;
        for listener in listeners {
            handle_lua_error(
                "paste",
                listener.call(paste_text.clone()),
                &mut ged!(mut &editor).feedback,
            );
        }
    }

    // Handle plug-in after key press mappings (if no errors occured)
    if let CEvent::Key(key) = event {
        let key_str = key_to_string(key.modifiers, key.code);
        match run_key(lua, &key_str, false) {
            Ok(false) if matches!(key.code, crossterm::event::KeyCode::F(_))
                || key_str.starts_with("ctrl_") || key_str.starts_with("alt_")
                || key_str.starts_with("meta_") || key_str.starts_with("super_") => {
                let name = key_str.replace(' ', "space");
                ged!(mut &editor).feedback = Feedback::Warning(format!("The key {name} is not bound"));
            }
            Err(err) => handle_lua_error(&key_str, Err(err), &mut ged!(mut &editor).feedback),
            _ => (),
        }
    }

    Ok(())
}

/// Handle a lua error, showing the user an informative error
fn handle_lua_error(key_str: &str, error: RResult<(), mlua::Error>, feedback: &mut Feedback) {
    match error {
        // All good
        Ok(()) => (),
        // Native Lua methods wrap the actionable error in a callback traceback.
        Err(mlua::Error::CallbackError { cause, .. }) => {
            handle_lua_error(key_str, Err((*cause).clone()), feedback);
        }
        // Handle a runtime error
        Err(RuntimeError(msg)) => {
            let msg = msg.split('\n').collect::<Vec<&str>>();
            // Extract description
            let description = msg.first().unwrap_or(&"No Message Text");
            // See if there is any additional error location information
            let mut error_line_finder = Searcher::new(r"^\s*(.+:\d+):.*$");
            let mut location_line = msg
                .iter()
                .skip(1)
                .position(|line| error_line_finder.lfind(line).is_some());
            // Don't attach additional location if description already includes it
            if error_line_finder.lfind(description).is_some() {
                location_line = None;
            }
            // Put together the message (attaching location if not already provided)
            let msg = if let Some(trace) = location_line {
                // There is additional line info, attach it
                let location = msg[trace + 1]
                    .to_string()
                    .trim()
                    .split(':')
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" on line ");
                format!("{location}: {description}")
            } else {
                (*description).to_string()
            };
            *feedback = Feedback::Error(msg.to_string());
        }
        // Handle a syntax error
        Err(SyntaxError { message, .. }) => {
            if key_str == "configuration" {
                let mut message = message.rsplit(':').take(2).collect::<Vec<&str>>();
                message.reverse();
                let message = message.join(":");
                *feedback =
                    Feedback::Error(format!("Syntax Error in config file on line {message}"));
            } else {
                *feedback = Feedback::Error(format!("Syntax Error: {message:?}"));
            }
        }
        // Other miscellaneous error
        Err(err) => {
            *feedback = Feedback::Error(format!("Failed to run Lua code: {err:?}"));
        }
    }
}

/// Handle opening files
fn handle_file_opening(editor: &AnyUserData, result: Result<()>, name: &str) {
    match result {
        Ok(()) => (),
        Err(OxError::AlreadyOpen { .. }) => {
            let len = ged!(&editor).files.len().saturating_sub(1);
            let current_ptr = ged!(&editor).ptr.clone();
            ged!(mut &editor).files.move_to(current_ptr, len);
        }
        Err(OxError::Kaolinite(kerr)) => match kerr {
            KError::Io(ioerr) => match ioerr.kind() {
                ErrorKind::NotFound => fatal_error(&format!("File '{name}' not found")),
                ErrorKind::PermissionDenied => {
                    fatal_error(&format!("Permission to read file '{name}' denied"));
                }
                ErrorKind::IsADirectory => {
                    fatal_error(&format!("'{name}' is a directory, not a file"));
                }
                ErrorKind::ReadOnlyFilesystem => fatal_error("You are on a read only file system"),
                ErrorKind::ResourceBusy => fatal_error(&format!("The resource '{name}' is busy")),
                ErrorKind::OutOfMemory => fatal_error("You are out of memory"),
                kind => fatal_error(&format!("I/O error occured: {kind:?}")),
            },
            _ => fatal_error(&format!("Backend error opening '{name}': {kerr:?}")),
        },
        result => fatal_error(&format!("Error opening file '{name}': {result:?}")),
    }
}

/// Apply startup options to actual tabs, since duplicate paths share a tab.
fn initialise_buffers(
    editor: &mut Editor,
    cli: &CommandLineInterface,
    stdin: Option<String>,
) -> Result<()> {
    let kind = cli.file_type.as_ref().map(|name| {
        config!(editor.config, document)
            .file_types
            .get_name(name)
            .unwrap_or_else(|| {
                eprintln!("ox: Invalid file type: {name}");
                std::process::exit(2);
            })
    });
    if let Some(text) = stdin {
        editor.new_document()?;
        if let Some(file) = editor.files.get_mut(&editor.ptr) {
            let doc = &mut file.doc;
            doc.edit_text(0..doc.file.len_chars(), &text, 0);
            doc.load_to(doc.size.h);
            if kind.is_none() {
                file.highlighter.run(&doc.lines);
            }
            if cli.flags.read_only {
                doc.mark_saved();
            }
        }
    } else {
        editor.files.move_to(editor.ptr.clone(), 0);
    }
    let read_only = cli.flags.read_only && editor.files.len() != 0;
    editor.new_if_empty()?;
    if let Some((tabs, _)) = editor.files.get_atom_mut(&editor.ptr) {
        let tab_width = config!(editor.config, document).tab_width;
        for file in tabs {
            if read_only {
                file.doc.info.read_only = true;
                // A missing path opened with -r cannot be created by Save All.
                file.doc.event_mgmt.force_not_with_disk = false;
            }
            if let Some(kind) = &kind {
                file.highlighter = kind.get_highlighter(&editor.config, tab_width);
                file.highlighter.run(&file.doc.lines);
                file.file_type = Some(kind.clone());
                file.explicit_type = true;
            }
        }
    }
    Ok(())
}

/// Run a command in the editor
fn run_editor_command(editor: &AnyUserData, cmd: &str, lua: &Lua) {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for ch in cmd.chars() {
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if ch.is_whitespace() {
            if started {
                words.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            if !started && matches!(ch, '\'' | '"') {
                quote = Some(ch);
            } else {
                word.push(ch);
            }
            started = true;
        }
    }
    if quote.is_some() {
        ged!(mut &editor).feedback = Feedback::Error("Unclosed quote in command".to_string());
        return;
    }
    if started {
        words.push(word);
    }
    if let [subcmd, arguments @ ..] = words.as_slice() {
        let result = (|| {
            let commands = lua.globals().get::<mlua::Table>("commands")?;
            let command = commands.get::<Option<mlua::Function>>(subcmd.as_str())?;
            let Some(command) = command else {
                ged!(mut &editor).feedback = Feedback::Error(format!("The command '{subcmd}' is not defined"));
                return Ok(());
            };
            command.call(lua.create_sequence_from(arguments.iter().map(String::as_str))?)
        })();
        handle_lua_error(subcmd, result, &mut ged!(mut &editor).feedback);
    }
}
