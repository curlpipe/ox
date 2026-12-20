/// Utilities for dealing with the command line interface of Ox
use jargon_args_ng::{Error, Jargon};
use std::io;
use std::io::{IsTerminal, Read};

/// Holds the version number of the crate
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Holds the help dialog
pub const HELP: &str = "\
Ox: A lightweight and flexible text editor

USAGE: ox [options] [folder] [files]

OPTIONS:
  --help, -h                   : Show this help message
  --version, -v                : Show the version number
  --diagnose                   : Diagnose common problems
  --config [path], -c [path]   : Specify the configuration file
  --readonly, -r               : Prevent opened files from writing
  --filetype [name], -f [name] : Set the file type of all initial buffers
  --config-assist              : Activate the configuration assistant
  --                           : Treat remaining arguments as paths

EXAMPLES:
  ox
  ox ./my-project
  ox test.txt
  ox test.txt test2.txt
  ox /home/user/docs/test.txt
  ox -c config.lua test.txt
  ox -r -c ~/.config/.oxrc -f Lua my_file.lua
  tree | ox -r
  ox --config-assist\
";

/// Read from the standard input
pub fn get_stdin() -> io::Result<Option<String>> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Ok(None);
    }
    let mut input = String::new();
    stdin.lock().read_to_string(&mut input)?;
    Ok((!input.is_empty()).then_some(input))
}

/// Flags for command line interface
#[allow(clippy::struct_excessive_bools)]
pub struct CommandLineInterfaceFlags {
    pub help: bool,
    pub version: bool,
    pub diagnose: bool,
    pub read_only: bool,
    pub config_assist: bool,
}

/// Struct to help with starting ox
pub struct CommandLineInterface {
    pub flags: CommandLineInterfaceFlags,
    pub file_type: Option<String>,
    pub config_path: String,
    pub to_open: Vec<String>,
}

impl CommandLineInterface {
    /// Create a new command line interface helper
    pub fn new() -> Result<Self, Error> {
        let mut j = Jargon::from_env()?;
        Ok(Self {
            flags: CommandLineInterfaceFlags {
                help: j.contains(["-h", "--help"]),
                version: j.contains(["-v", "--version"]),
                diagnose: j.contains("--diagnose"),
                read_only: j.contains(["-r", "--readonly"]),
                config_assist: j.contains("--config-assist"),
            },
            file_type: j.option_arg(["-f", "--filetype"])?,
            config_path: j
                .option_arg(["-c", "--config"])?
                .unwrap_or_else(|| "~/.oxrc".to_string()),
            to_open: j.finish()?,
        })
    }

    /// Handle options that won't need to start the editor
    pub fn basic_options(&self) {
        if self.flags.help {
            println!("{HELP}");
            std::process::exit(0);
        } else if self.flags.version {
            println!("{VERSION}");
            std::process::exit(0);
        } else if self.flags.diagnose {
            crate::diagnose::run(&self.config_path);
            std::process::exit(0);
        }
    }
}
