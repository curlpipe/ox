/// Main functionality of the editor
use crate::config;
use crate::config::{Config, Indentation};
use crate::error::{OxError, Result};
use crate::ui::{size, Feedback, Terminal};
use crossterm::event::{
    Event as CEvent, KeyCode as KCode, KeyModifiers as KMod, MouseEvent, MouseEventKind,
};
use kaolinite::event::{Error as KError, Event};
use kaolinite::utils::{file_or_dir, get_absolute_path, get_file_name};
use kaolinite::{Document, Loc};
use mlua::{Error as LuaError, FromLua, Lua, Value};
use std::env;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Instant;
use synoptic::Highlighter;

mod cursor;
mod documents;
mod editing;
mod filetree;
mod filetypes;
mod interface;
mod macros;
mod mouse;
mod scanning;

pub use cursor::{allowed_by_multi_cursor, handle_multiple_cursors};
pub use documents::{FileContainer, FileLayout};
pub use filetree::{FTParts, FileTree};
pub use filetypes::{FileType, FileTypes};
pub use interface::RenderCache;
pub use macros::{DocumentMouse, MacroMan};

/// For managing all editing and rendering of cactus
#[allow(clippy::struct_excessive_bools)]
pub struct Editor {
    /// Interface for writing to the terminal
    pub terminal: Terminal,
    /// Whether to rerender the editor on the next cycle
    pub needs_rerender: bool,
    /// Configuration information for the editor
    pub config: Config,
    /// Storage of all the documents opened in the editor
    pub files: FileLayout,
    /// Pointer to the document that is currently being edited
    pub ptr: Vec<usize>,
    /// true if the editor is still running, false otherwise
    pub active: bool,
    /// true if the editor should show a greeting message on next render
    pub greet: bool,
    /// The feedback message to display below the status line
    pub feedback: Feedback,
    /// Will be some if there is an outstanding command to be run
    pub command: Option<String>,
    /// Will store the last time the editor was interacted with (to track inactivity)
    pub last_active: Instant,
    /// Used for storing amount to push document down
    pub push_down: usize,
    /// Used to cache the location of the configuration file
    pub config_path: String,
    /// Flag to determine whether or not the editor is under control by a plug-in
    pub plugin_active: bool,
    /// Stores the last click the user made (in order to detect double-click)
    pub last_click: Option<(Instant, MouseEvent)>,
    /// Stores whether or not we're in a double click
    pub alt_click_state: Option<(Loc, Loc)>,
    /// Macro manager
    pub macro_man: MacroMan,
    /// Render cache
    pub render_cache: RenderCache,
    pub splits: crate::splits::Splits,
    /// Project directory shared by search and the file tree.
    project_root: Option<String>,
    /// For storing the current file tree value
    pub file_tree: Option<FileTree>,
    /// The selected file in the file tree
    pub file_tree_selection: Option<String>,
    /// For caching a pointer to go back to when in a file tree
    pub old_ptr: Vec<usize>,
}

fn detect_root(dir: &Path) -> &Path {
    // Prefer the nearest repository or build manifest, including nested packages.
    let markers = [
        ".git", "Cargo.toml", "package.json", "pyproject.toml", "go.mod",
        "pom.xml", "build.gradle", "CMakeLists.txt", "Makefile",
    ];
    if let Some(root) = dir.ancestors().find(|p| markers.iter().any(|m| p.join(m).exists())) {
        return root;
    }
    let common = ["src", "lib", "bin", "build", "dist", "tests", "test", "include", "out", "target"];
    dir.ancestors()
        .find(|p| p.file_name().and_then(|s| s.to_str()).is_some_and(|s| !common.contains(&s)))
        .unwrap_or(dir)
}

impl Editor {
    /// Create a new instance of the editor
    pub fn new(lua: &Lua) -> Result<Self> {
        let config = Config::new(lua)?;
        Ok(Self {
            files: FileLayout::Atom(vec![], 0),
            ptr: vec![],
            terminal: Terminal::new(config.terminal.clone()),
            config,
            active: true,
            greet: false,
            needs_rerender: true,
            feedback: Feedback::None,
            command: None,
            last_active: Instant::now(),
            push_down: 1,
            config_path: "~/.oxrc".to_string(),
            plugin_active: false,
            last_click: None,
            alt_click_state: None,
            macro_man: MacroMan::default(),
            render_cache: RenderCache::default(),
            splits: Default::default(),
            project_root: None,
            file_tree: None,
            file_tree_selection: None,
            old_ptr: vec![],
        })
    }

    /// Initialise the editor
    pub fn init(&mut self) -> Result<()> {
        self.terminal.start()?;
        Ok(())
    }

    /// Function to create a new document (without moving to it)
    pub fn blank(&mut self) -> Result<()> {
        let mut size = self.splits.screen.map_or_else(size, Ok)?;
        size.h = size.h.saturating_sub(1 + self.push_down);
        let mut doc = Document::new(size);
        doc.set_tab_width(config!(self.config, document).tab_width);
        doc.event_mgmt.force_not_with_disk = true;
        // Load all the lines within viewport into the document
        doc.load_to(size.h);
        // Update in the syntax highlighter
        let mut highlighter = Highlighter::new(4);
        highlighter.run(&doc.lines);
        // Add document to documents
        let file = FileContainer {
            highlighter,
            file_type: Some(FileType::default()),
            doc,
        };
        if let Some((files, ptr)) = self.files.get_atom_mut(&self.ptr) {
            files.insert((*ptr + 1).min(files.len()), file);
        }
        Ok(())
    }

    pub fn open_pane(&mut self, edge: crate::ui::Edge, pane: FileLayout) {
        self.files.split(&mut self.ptr, edge, pane);
        self.cache_old_ptr(&self.ptr.clone());
    }

    /// Create a new document and move to it
    pub fn new_document(&mut self) -> Result<()> {
        self.blank()?;
        self.next();
        Ok(())
    }

    /// Create a blank document if none are already opened
    pub fn new_if_empty(&mut self) -> Result<()> {
        if self.splits.fullscreen() && self.files.len() == 0 {
            return Ok(());
        }
        let cache = self.ptr.clone();
        // For each atom, ensure they have files in them
        while let Some(empty_idx) = self.files.empty_atom() {
            // This atom doesn't have a file in it, add a blank one and enable greeting message
            self.ptr = empty_idx;
            self.blank()?;
            self.greet = config!(self.config, greeting_message).enabled;
        }
        // Restore original pointer position
        self.ptr = cache;
        Ok(())
    }

    /// The first named document sets the root until the user chooses another folder.
    fn detect_project(&mut self, file: &str) {
        if self.project_root.is_none() {
            self.project_root = Path::new(file).parent().map(|dir| {
                detect_root(dir).to_string_lossy().into_owned()
            });
        }
    }

    fn project_root(&self) -> Result<String> {
        self.project_root.clone().or_else(kaolinite::utils::get_cwd).ok_or(OxError::InvalidPath)
    }

    /// Explicit folder selection takes precedence over automatic detection.
    pub fn open_project(&mut self, folder: &str) -> Result<()> {
        self.project_root = Some(self.open_file_tree(folder)?);
        self.greet = false;
        Ok(())
    }

    /// Function to open a document into the editor
    pub fn open(&mut self, file_name: &str) -> Result<()> {
        let file = self.open_fc(file_name)?;
        if let Some((files, ptr)) = self.files.get_atom_mut(&self.ptr) {
            // Atom already exists
            files.insert((*ptr + 1).min(files.len()), file);
        } else {
            // Atom ought to be created
            self.files = FileLayout::Atom(vec![file], 0);
        }
        Ok(())
    }

    /// Function to create a file container
    pub fn open_fc(&mut self, file_name: &str) -> Result<FileContainer> {
        // Reject the opening of directories
        if file_or_dir(file_name) != "file" {
            return Err(OxError::Kaolinite(KError::Io(std::io::Error::new(
                std::io::ErrorKind::IsADirectory,
                "This is a directory, not a file",
            ))));
        }
        // Check if a file is already opened
        if let Some((idx, ptr)) =
            self.already_open(&get_absolute_path(file_name).unwrap_or_default())
        {
            // Move to existing file
            self.ptr.clone_from(&idx);
            self.files.move_to(idx, ptr);
            // Send out error message
            let file = get_file_name(file_name).unwrap_or_default();
            return Err(OxError::AlreadyOpen { file });
        }
        let mut size = size()?;
        size.h = size.h.saturating_sub(1 + self.push_down);
        let mut doc = Document::open(size, file_name)?;
        if let Some(path) = &doc.file_name {
            self.detect_project(path);
        }
        // Collect various data from the document
        let tab_width = config!(self.config, document).tab_width;
        doc.set_tab_width(tab_width);
        doc.load_to(size.h);
        let file_type = config!(self.config, document).file_types.identify(&mut doc);
        // Update in the syntax highlighter
        let mut highlighter = file_type.as_ref().map_or_else(
            || Highlighter::new(tab_width),
            |t| t.get_highlighter(&self.config, tab_width),
        );
        highlighter.run(&doc.lines);
        // Add in the file
        let file = FileContainer {
            doc,
            highlighter,
            file_type,
        };
        Ok(file)
    }

    // Both tree clicks and search results should reuse an existing tab.
    fn focus_file(&mut self, name: &str) -> Result<()> {
        let ptr = self.ptr.clone();
        if matches!(self.files.get_raw(&ptr), Some(FileLayout::FileTree)) {
            self.ptr.clone_from(&self.old_ptr);
            self.ptr.insert(0, 1);
        }
        match self.open(name) {
            Ok(()) => self.next(),
            Err(OxError::AlreadyOpen { .. }) => (),
            Err(err) => {
                self.ptr = ptr;
                return Err(err);
            }
        }
        self.update_cwd();
        Ok(())
    }

    /// Function to ask the user for a file to open
    pub fn open_document(&mut self) -> Result<()> {
        let path = self.path_prompt()?;
        if Path::new(&path).is_dir() {
            return self.open_project(&path);
        }
        self.focus_file(&path)
    }

    /// Function to try opening a document, and if it doesn't exist, create it
    pub fn open_or_new(&mut self, file_name: String) -> Result<()> {
        let file = self.open(&file_name);
        if let Err(OxError::Kaolinite(KError::Io(ref os))) = file {
            if os.kind() == ErrorKind::NotFound || os.kind() == ErrorKind::IsADirectory {
                // Create a new document if not found
                self.blank()?;
                let file_name = std::path::absolute(file_name)?.to_string_lossy().into_owned();
                self.detect_project(&file_name);
                if let Some((files, _)) = self.files.get_atom_mut(&self.ptr) {
                    let file = files.last_mut().unwrap();
                    file.doc.file_name = Some(file_name);
                    // Work out information for the document
                    let tab_width = config!(self.config, document).tab_width;
                    let file_type = config!(self.config, document)
                        .file_types
                        .identify(&mut file.doc);
                    // Set up the document
                    file.doc.set_tab_width(tab_width);
                    // Attach the correct highlighter
                    let highlighter = file_type.clone().map_or(Highlighter::new(tab_width), |t| {
                        t.get_highlighter(&self.config, tab_width)
                    });
                    file.highlighter = highlighter;
                    file.highlighter.run(&file.doc.lines);
                    file.file_type = file_type;
                }
                Ok(())
            } else {
                file
            }
        } else {
            file
        }
    }

    /// Determine if a file is already open
    pub fn already_open(&mut self, abs_path: &str) -> Option<(Vec<usize>, usize)> {
        self.files.find(abs_path)
    }

    /// save the document to the disk
    pub fn save(&mut self) -> Result<()> {
        if let Some(doc) = self.try_doc_mut() {
            if doc.file_name.is_none() && !doc.info.read_only {
                return self.save_as();
            }
            // Perform the save
            doc.save()?;
            // All done
            self.feedback = Feedback::Info("Document saved successfully".to_string());
        }
        Ok(())
    }

    /// save the document to the disk at a specified path
    pub fn save_as(&mut self) -> Result<()> {
        if self.try_doc().is_some() {
            let file_name = self.prompt("Save as")?;
            let doc = self.try_doc().unwrap();
            let unnamed = doc.file_name.is_none();
            doc.save_new(&file_name)?;
            let switch = if unnamed {
                true
            } else {
                match self.prompt("File saved. Continue editing the new file? [y/N]") {
                    Ok(answer) => answer.trim().eq_ignore_ascii_case("y")
                        || answer.trim().eq_ignore_ascii_case("yes"),
                    Err(OxError::Cancelled) => false,
                    Err(err) => return Err(err),
                }
            };
            if switch {
                let path = get_absolute_path(&file_name).ok_or(OxError::InvalidPath)?;
                self.detect_project(&path);
                let tab_width = config!(self.config, document).tab_width;
                if let Some((files, ptr)) = self.files.get_atom_mut(&self.ptr) {
                    let file = files.get_mut(*ptr).unwrap();
                    // Set the file name
                    file.doc.file_name = Some(path);
                    // Update the file type
                    file.file_type = config!(self.config, document)
                        .file_types
                        .identify(&mut file.doc);
                    // Reattach an appropriate highlighter
                    let highlighter = file
                        .file_type
                        .clone()
                        .map_or(Highlighter::new(tab_width), |t| {
                            t.get_highlighter(&self.config, tab_width)
                        });
                    file.highlighter = highlighter;
                    file.highlighter.run(&file.doc.lines);
                    // Set up to date with disk
                    file.doc.mark_saved();
                }
                self.update_cwd();
            }
            // Commit events to event manager (for undo / redo)
            self.try_doc_mut().unwrap().commit();
            // All done
            self.feedback = Feedback::Info(format!("Document saved as {file_name} successfully"));
        }
        Ok(())
    }

    /// Save all the open documents to the disk
    pub fn save_all(&mut self) -> Result<()> {
        let mut first_error = None;
        self.files.for_each_file_mut(&mut |file| {
            if !file.doc.info.read_only {
                if let Err(err) = file.doc.save() {
                    first_error.get_or_insert(err);
                }
            }
        });
        if let Some(err) = first_error {
            return Err(err.into());
        }
        self.feedback = Feedback::Info("Saved documents".to_string());
        Ok(())
    }

    /// Quit the editor
    pub fn quit(&mut self) -> Result<()> {
        match self.files.get_raw(&self.ptr) {
            Some(FileLayout::Atom(fcs, ptr)) => {
                let msg = "This document isn't saved, press Ctrl + Q to force quit or Esc to cancel";
                if !fcs[*ptr].doc.is_saved() && !self.confirm(msg)? {
                    return Ok(());
                }
                let (files, current) = self.files.get_atom_mut(&self.ptr).unwrap();
                files.remove(*current);
                if files.is_empty() {
                    self.files.close_pane(&mut self.ptr);
                } else {
                    self.prev();
                }
            }
            Some(FileLayout::Terminal(_)) => self.files.close_pane(&mut self.ptr),
            _ => (),
        }
        // A plugin may keep running after the last document closes.
        self.active = !matches!(
            self.files,
            FileLayout::None | FileLayout::FileTree | FileLayout::Terminal(_)
        );
        if !self.active {
            self.splits.promote_last();
            self.active = !self.splits.is_empty();
        }
        Ok(())
    }

    /// Move to the next document opened in the editor
    pub fn next(&mut self) {
        if let Some((files, ptr)) = self.files.get_atom_mut(&self.ptr) {
            if *ptr + 1 < files.len() {
                *ptr += 1;
                self.update_cwd();
            }
        }
    }

    /// Move to the previous document opened in the editor
    pub fn prev(&mut self) {
        if let Some((_, ptr)) = self.files.get_atom_mut(&self.ptr) {
            if *ptr != 0 {
                *ptr = ptr.saturating_sub(1);
                self.update_cwd();
            }
        }
    }

    /// Updates the current working directory of the editor
    pub fn update_cwd(&self) {
        if let Some(doc) = self.try_doc() {
            if let Some(name) = &doc.file_name {
                let file = Path::new(&name);
                if let Some(cwd) = file.parent() {
                    let _ = env::set_current_dir(cwd);
                }
            }
        }
    }

    /// Try to get a document
    pub fn try_doc(&self) -> Option<&Document> {
        self.files.get(&self.ptr).map(|file| &file.doc)
    }

    /// Try to get a document
    pub fn try_doc_mut(&mut self) -> Option<&mut Document> {
        self.files
            .get_mut(&self.ptr)
            .map(|file| &mut file.doc)
    }

    /// Returns a document at a certain index
    pub fn get_doc(&mut self, idx: usize) -> &mut Document {
        &mut self.files.get_atom_mut(&self.ptr).unwrap().0[idx].doc
    }

    /// Load the configuration values
    pub fn load_config(&mut self, path: &str, lua: &Lua) -> Option<LuaError> {
        let source = Config::get_user_provided_config(path);
        self.apply_config(path, source.as_deref(), lua)
    }

    /// Refresh the file types after the config and plugins have run.
    pub fn load_file_types(&mut self, lua: &Lua) {
        let file_types = lua.globals().get("file_types").unwrap_or(Value::Nil);
        self.config
            .document
            .borrow_mut::<config::Document>()
            .unwrap()
            .file_types = FileTypes::from_lua(file_types, lua).unwrap_or_default();
    }

    /// Apply a configuration that startup has already read from disk.
    pub fn apply_config(
        &mut self,
        path: &str,
        source: Option<&str>,
        lua: &Lua,
    ) -> Option<LuaError> {
        self.config_path = shellexpand::full(path).ok()
            .and_then(|path| std::path::absolute(path.as_ref()).ok())
            .map_or_else(|| path.to_string(), |path| path.to_string_lossy().into_owned());
        let result = Config::read(source, lua);
        // Display any warnings if the user configuration couldn't be found
        match result {
            Ok(()) => (),
            Err(OxError::Config { msg }) => {
                if msg == "Not Found" {
                    let warn =
                        "No configuration file found, using default configuration".to_string();
                    self.feedback = Feedback::Warning(warn);
                }
            }
            Err(OxError::Lua(err)) => return Some(err),
            _ => unreachable!(),
        }
        // Calculate the correct push down based on config
        self.push_down = usize::from(config!(self.config, tab_line).enabled);
        None
    }

    /// Handle event
    pub fn handle_event(&mut self, lua: &Lua, event: CEvent) -> Result<()> {
        // Determine if a rerender is needed
        self.needs_rerender = match event {
            CEvent::Mouse(event) => event.kind != MouseEventKind::Moved,
            _ => true,
        };
        // Pass event down to special handlers
        match event {
            CEvent::Key(key) => self.handle_key_event(key.modifiers, key.code)?,
            CEvent::Resize(_, _) => self.handle_resize(lua)?,
            CEvent::Mouse(mouse_event) => self.handle_mouse_event(lua, mouse_event)?,
            CEvent::Paste(text) => self.handle_paste(&text)?,
            _ => (),
        }
        Ok(())
    }

    /// Handle key event
    pub fn handle_key_event(&mut self, modifiers: KMod, code: KCode) -> Result<()> {
        match self.files.get_raw_mut(&self.ptr) {
            // File tree key behaviour
            Some(FileLayout::FileTree) => match (modifiers, code) {
                (KMod::NONE, KCode::Up) => self.file_tree_select_up(),
                (KMod::NONE, KCode::Down) => self.file_tree_select_down(),
                (KMod::NONE, KCode::Enter) => self.file_tree_open_node()?,
                (KMod::CONTROL, KCode::Up) => self.file_tree_move_to_top(),
                (KMod::CONTROL, KCode::Down) => self.file_tree_move_to_bottom(),
                (KMod::CONTROL, KCode::Enter) => self.file_tree_move_into(),
                (KMod::NONE, KCode::Char('n')) => self.file_tree_new()?,
                (KMod::NONE, KCode::Char('d')) => self.file_tree_delete()?,
                (KMod::NONE, KCode::Char('m')) => self.file_tree_move()?,
                (KMod::NONE, KCode::Char('c')) => self.file_tree_copy()?,
                _ => (),
            },
            // Terminal behaviour
            #[cfg(not(target_os = "windows"))]
            Some(FileLayout::Terminal(term)) => match (modifiers, code) {
                (KMod::NONE, KCode::Enter) => term.lock().unwrap().char_input('\n')?,
                (KMod::SHIFT | KMod::NONE, KCode::Char(ch)) => {
                    term.lock().unwrap().char_input(ch)?;
                }
                (KMod::NONE, KCode::Backspace) => term.lock().unwrap().char_pop(),
                (KMod::CONTROL, KCode::Char('l')) => term.lock().unwrap().clear()?,
                _ => (),
            },
            // File behaviour
            _ => {
                // Check period of inactivity
                let end = Instant::now();
                let inactivity = end.duration_since(self.last_active).as_millis() as usize;
                // Commit if over user-defined period of inactivity
                if inactivity > config!(self.config, document).undo_period * 1000 {
                    self.try_doc_mut().unwrap().commit();
                }
                // Register this activity
                self.last_active = Instant::now();
                // Editing - these key bindings can't be modified (only added to)!
                match (modifiers, code) {
                    // Core key bindings (non-configurable behaviour)
                    (KMod::SHIFT | KMod::NONE, KCode::Char(ch)) => self.character(ch)?,
                    (KMod::NONE, KCode::Tab) => self.handle_tab()?,
                    (KMod::NONE, KCode::Backspace) => self.backspace()?,
                    (KMod::NONE, KCode::Delete) => self.delete()?,
                    (KMod::NONE, KCode::Enter) => self.enter()?,
                    _ => (),
                }
            }
        }
        Ok(())
    }

    /// Handle resize
    pub fn handle_resize(&mut self, lua: &Lua) -> Result<()> {
        // Rerender the editor (that'll handle everything with the new size)
        self.needs_rerender = true;
        self.render(lua)
    }

    /// Handle paste
    pub fn handle_paste(&mut self, text: &str) -> Result<()> {
        let playing = self.macro_man.playing;
        // If we're playing back a macro, use the last text the user copied
        // (to prevent hard-coded pasting).
        let text = if self.macro_man.playing {
            self.terminal.last_copy.clone()
        } else {
            text.to_owned()
        };
        if let Some(doc) = self.try_doc_mut() {
            if doc.info.read_only || text.is_empty() {
                return Ok(());
            }
            // Group selection removal and pasted text into a single undo step.
            if !playing {
                doc.commit();
            }
            doc.remove_selection();
            doc.exe(Event::Insert(doc.char_loc(), text))?;
            if !playing {
                doc.commit();
            }
            self.reload_highlight();
        }
        Ok(())
    }

    /// Handle tab character being inserted
    pub fn handle_tab(&mut self) -> Result<()> {
        if config!(self.config, document).indentation == Indentation::Tabs {
            self.character('\t')?;
        } else {
            let tab_width = config!(self.config, document).tab_width;
            for _ in 0..tab_width {
                self.character(' ')?;
            }
        }
        Ok(())
    }
}
