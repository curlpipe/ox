/// For general configuration
use crate::editor::{FileType, FileTypes};
use crate::error::{OxError, Result};
use mlua::prelude::*;
use std::fmt::{Display, Error, Formatter};
use std::sync::{Arc, Mutex};

pub mod assistant;
mod colors;
mod editor;
mod highlighting;
mod interface;
mod keys;
mod runner;
mod tasks;

pub use colors::{Color, Colors};
pub use highlighting::SyntaxHighlighting;
pub use interface::{GreetingMessage, HelpMessage, LineNumbers, StatusLine, TabLine, Terminal};
pub use keys::{get_listeners, key_to_string, project_opened, run_key};
pub use tasks::TaskManager;

/// Issue a warning to the user
fn issue_warning(msg: &str) {
    eprintln!("[WARNING] {msg}");
}

/// This contains the default configuration lua file
pub const DEFAULT_CONFIG: &str = include_str!("../../config/.oxrc");

/// Default plug-in code to use
const PAIRS: &str = include_str!("../../plugins/pairs.lua");
const AUTOINDENT: &str = include_str!("../../plugins/autoindent.lua");
const QUICKCOMMENT: &str = include_str!("../../plugins/quickcomment.lua");
const FILE_TREE: &str = include_str!("../../plugins/file_tree.lua");
pub const BUILTINS: [(&str, &str); 4] = [
    ("file_tree.lua", FILE_TREE),
    ("autoindent.lua", AUTOINDENT),
    ("quickcomment.lua", QUICKCOMMENT),
    ("pairs.lua", PAIRS),
];

/// This contains the code for setting up plug-in infrastructure
pub const PLUGIN_BOOTSTRAP: &str = include_str!("../plugin/bootstrap.lua");

/// This contains the code for running the plugins
pub const PLUGIN_RUN: &str = include_str!("../plugin/run.lua");

/// This contains the code for plug-ins to use networking
pub const PLUGIN_NETWORKING: &str = include_str!("../plugin/networking.lua");

/// This contains the code for running the plugins
pub const PLUGIN_MANAGER: &str = include_str!("../plugin/plugin_manager.lua");

/// A nice macro to quickly interpret configuration
#[macro_export]
macro_rules! config {
    ($cfg:expr, document) => {
        $cfg.document.borrow::<$crate::config::Document>().unwrap()
    };
    ($cfg:expr, colors) => {
        $cfg.colors.borrow::<$crate::config::Colors>().unwrap()
    };
    ($cfg:expr, syntax) => {
        $cfg.syntax_highlighting
            .borrow::<$crate::config::SyntaxHighlighting>()
            .unwrap()
    };
    ($cfg:expr, line_numbers) => {
        $cfg.line_numbers
            .borrow::<$crate::config::LineNumbers>()
            .unwrap()
    };
    ($cfg:expr, status_line) => {
        $cfg.status_line
            .borrow::<$crate::config::StatusLine>()
            .unwrap()
    };
    ($cfg:expr, tab_line) => {
        $cfg.tab_line.borrow::<$crate::config::TabLine>().unwrap()
    };
    ($cfg:expr, greeting_message) => {
        $cfg.greeting_message
            .borrow::<$crate::config::GreetingMessage>()
            .unwrap()
    };
    ($cfg:expr, help_message) => {
        $cfg.help_message
            .borrow::<$crate::config::HelpMessage>()
            .unwrap()
    };
    ($cfg:expr, terminal) => {
        $cfg.terminal.borrow::<$crate::config::Terminal>().unwrap()
    };
}

/// The struct that holds all the configuration information
#[derive(Debug)]
pub struct Config {
    pub syntax_highlighting: LuaAnyUserData,
    pub line_numbers: LuaAnyUserData,
    pub colors: LuaAnyUserData,
    pub status_line: LuaAnyUserData,
    pub tab_line: LuaAnyUserData,
    pub greeting_message: LuaAnyUserData,
    pub help_message: LuaAnyUserData,
    pub terminal: LuaAnyUserData,
    pub document: LuaAnyUserData,
    pub task_manager: Arc<Mutex<TaskManager>>,
}

/// Background downloads and diagnostics use the same bounded HTTP client.
pub fn setup_worker(lua: &Lua) -> LuaResult<()> {
    register_plugin_helpers(lua)?;
    lua.globals().set("editor", lua.create_userdata(editor::Worker)?)?;
    lua.load(PLUGIN_BOOTSTRAP).exec()?;
    lua.load(PLUGIN_NETWORKING).exec()?;
    lua.globals().get::<LuaTable>("http")?.set("bounded", true)
}

/// Share the same plugin registry and shell bridge with the editor and workers.
fn register_plugin_helpers(lua: &Lua) -> LuaResult<()> {
    lua.globals().set("is_builtin_plugin", lua.create_function(|_, path: String| {
        Ok(BUILTINS.iter().any(|(name, _)| std::path::Path::new(&path).ends_with(name)))
    })?)?;
    lua.globals().set(
        "process_output",
        lua.create_function(|_, (program, args): (String, Option<Vec<String>>)| {
            let mut command = std::process::Command::new(&program);
            if let Some(args) = &args {
                command.args(args);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt as _;
                if args.is_none() {
                    command = std::process::Command::new("cmd.exe");
                    command.args(["/D", "/S", "/C"]).raw_arg(format!("\"{program}\""));
                }
                // A child attached to the console can reset its shared input mode.
                command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            Ok(match command.output() {
                Ok(output) => (
                    String::from_utf8_lossy(&output.stdout).into_owned(),
                    output.status.code().unwrap_or(-1),
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                ),
                Err(error) => (String::new(), -1, error.to_string()),
            })
        })?,
    )
}

impl Config {
    /// Take a lua instance, inject all the configuration tables and return a default config struct
    pub fn new(lua: &Lua) -> Result<Self> {
        // Set up structs to populate (the default values will be thrown away)
        let syntax_highlighting = lua.create_userdata(SyntaxHighlighting::default())?;
        let line_numbers = lua.create_userdata(LineNumbers::default())?;
        let greeting_message = lua.create_userdata(GreetingMessage::default())?;
        let help_message = lua.create_userdata(HelpMessage::default())?;
        let colors = lua.create_userdata(Colors::default())?;
        let status_line = lua.create_userdata(StatusLine::default())?;
        let tab_line = lua.create_userdata(TabLine::default())?;
        let terminal = lua.create_userdata(Terminal::default())?;
        let document = lua.create_userdata(Document::default())?;

        // Set up the task manager
        let task_manager = Arc::new(Mutex::new(TaskManager::default()));
        // Short-lived sessions (including setup) should release their timer thread.
        let timer = Arc::downgrade(&task_manager);
        std::thread::spawn(move || {
            while let Some(manager) = timer.upgrade() {
                manager.lock().unwrap().cycle();
                drop(manager);
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        });

        // Push in configuration globals
        let globals = lua.globals();
        globals.set("syntax", syntax_highlighting.clone())?;
        globals.set("line_numbers", line_numbers.clone())?;
        globals.set("greeting_message", greeting_message.clone())?;
        globals.set("help_message", help_message.clone())?;
        globals.set("status_line", status_line.clone())?;
        globals.set("tab_line", tab_line.clone())?;
        globals.set("colors", colors.clone())?;
        globals.set("terminal", terminal.clone())?;
        globals.set("document", document.clone())?;
        // Legacy global. New plugins should read editor.cwd.
        globals.set(
            "get_cwd",
            lua.create_function(|_, ()| Ok(kaolinite::utils::get_cwd()))?,
        )?;
        register_plugin_helpers(lua)?;

        // Define task list
        let task_manager_clone = Arc::clone(&task_manager);
        let get_task_list = lua.create_function(move |_, ()| {
            Ok(format!(
                "{:?}",
                task_manager_clone.lock().unwrap().execution_list()
            ))
        })?;
        globals.set("get_task_list", get_task_list)?;

        // Provide a function "after" to run a function after n seconds
        let task_manager_clone = Arc::clone(&task_manager);
        let after = lua.create_function(move |_, args: (isize, String)| {
            let (delay, target) = args;
            task_manager_clone
                .lock()
                .unwrap()
                .attach(delay, target, false);
            Ok(())
        })?;
        globals.set("after", after)?;

        // Provide a function "every" to run a function every n seconds
        let task_manager_clone = Arc::clone(&task_manager);
        let every = lua.create_function(move |_, args: (isize, String)| {
            let (delay, target) = args;
            task_manager_clone
                .lock()
                .unwrap()
                .attach(delay, target, true);
            Ok(())
        })?;
        globals.set("every", every)?;

        Ok(Config {
            syntax_highlighting,
            line_numbers,
            colors,
            status_line,
            tab_line,
            greeting_message,
            help_message,
            terminal,
            document,
            task_manager,
        })
    }

    /// Run the bundled defaults, optional user configuration and built-in plugins in order.
    pub fn read(user_config: Option<&str>, lua: &Lua) -> Result<()> {
        let globals = lua.globals();
        globals.set("plugins", lua.create_table()?)?;
        globals.set("builtins", lua.create_table()?)?;
        globals.set("plugin_issues", false)?;
        // Load the default config to start with
        lua.load(DEFAULT_CONFIG).exec()?;

        let user_provided_config = user_config.is_some();
        if let Some(config) = user_config {
            // Reset plugin status based on built-in configuration file
            globals.set("plugins", lua.create_table()?)?;
            globals.set("builtins", lua.create_table()?)?;
            globals.set("plugin_issues", false)?;
            // Load in user-defined configuration file
            lua.load(config).exec()?;
        }

        // Use the embedded copy only when the plugin is requested and no local copy was found.
        globals.set("global_event_mapping", lua.create_table()?)?;
        let run_plugin = globals.get::<LuaFunction>("run_plugin")?;
        let requested = globals.get::<LuaTable>("builtins")?
            .sequence_values::<String>().collect::<mlua::Result<Vec<_>>>()?;
        for (name, code) in BUILTINS {
            if requested.iter().any(|path| std::path::Path::new(path).ends_with(name)) {
                run_plugin.call::<()>(lua.load(code).into_function()?)?;
            }
        }

        // Return result
        if user_provided_config {
            Ok(())
        } else {
            let msg = "Not Found".to_string();
            Err(OxError::Config { msg })
        }
    }

    /// Read the user-provided config
    pub fn get_user_provided_config(path: &str) -> Option<String> {
        let path = shellexpand::full(path).ok()?;
        std::fs::read_to_string(path.as_ref()).ok()
    }

}

#[derive(Debug, PartialEq)]
pub enum Indentation {
    Tabs,
    Spaces,
}

impl Display for Indentation {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::result::Result<(), Error> {
        write!(
            f,
            "{}",
            match self {
                Self::Tabs => "tabs",
                Self::Spaces => "spaces",
            }
        )
    }
}

impl From<String> for Indentation {
    /// Interpret an indentation setting from a string format
    fn from(s: String) -> Self {
        match s.as_str() {
            "spaces" => Self::Spaces,
            _ => Self::Tabs,
        }
    }
}

#[derive(Debug)]
pub struct Document {
    pub tab_width: usize,
    pub indentation: Indentation,
    pub undo_period: usize,
    pub wrap_cursor: bool,
    pub file_types: FileTypes,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            tab_width: 4,
            indentation: Indentation::Tabs,
            undo_period: 10,
            wrap_cursor: true,
            file_types: FileTypes::default(),
        }
    }
}

impl LuaUserData for Document {
    fn add_fields<F: LuaUserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("tab_width", |_, document| Ok(document.tab_width));
        fields.add_field_method_set("tab_width", |_, this, value| {
            this.tab_width = if value == 0 {
                issue_warning("Tab width must be positive. Using the default of 4.");
                Self::default().tab_width
            } else {
                value
            };
            Ok(())
        });
        fields.add_field_method_get("indentation", |_, document| {
            Ok(document.indentation.to_string())
        });
        fields.add_field_method_set("indentation", |_, this, value: String| {
            this.indentation = value.into();
            Ok(())
        });
        fields.add_field_method_get("undo_period", |_, document| Ok(document.undo_period));
        fields.add_field_method_set("undo_period", |_, this, value| {
            this.undo_period = value;
            Ok(())
        });
        fields.add_field_method_get("wrap_cursor", |_, document| Ok(document.wrap_cursor));
        fields.add_field_method_set("wrap_cursor", |_, this, value| {
            this.wrap_cursor = value;
            Ok(())
        });
    }
}

impl FromLua for FileTypes {
    fn from_lua(value: LuaValue, _: &Lua) -> std::result::Result<Self, LuaError> {
        let mut result = vec![];
        if let LuaValue::Table(table) = value {
            for entry in table.pairs::<String, LuaValue>() {
                let Ok((name, value)) = entry else {
                    issue_warning("Skipping file type with invalid name");
                    continue;
                };
                let LuaValue::Table(info) = value else {
                    issue_warning(&format!("Skipping file type {name}: expected a table"));
                    continue;
                };
                let (Ok(icon), Ok(color)) = (info.get::<String>("icon"), info.get::<String>("color")) else {
                    issue_warning(&format!("Skipping file type {name}: expected icon and color"));
                    continue;
                };
                let list = |key| {
                    let Ok(values) = info.get::<LuaTable>(key) else {
                        return Vec::new();
                    };
                    values
                        .pairs::<usize, String>()
                        .filter_map(|entry| entry.ok().map(|(_, value)| value))
                        .collect()
                };
                let extensions = list("extensions");
                let files = list("files");
                let modelines = list("modelines").into_iter().filter_map(|pattern| {
                    synoptic::Regex::new(&format!(r"^(?:{pattern})\s*$")).map_err(|_| {
                        issue_warning(&format!("Invalid modeline for {name}: {pattern:?}"));
                    }).ok()
                }).collect();
                result.push(FileType {
                    name,
                    icon,
                    files,
                    extensions,
                    modelines,
                    color,
                });
            }
        }
        // Lua table iteration is unordered. Break ties within a match category by type name.
        result.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(Self { types: result })
    }
}
