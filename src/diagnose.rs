use crate::{cli::VERSION, config, ui};
use mlua::{Lua, ObjectLike, Table};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

mod display;
mod external;
mod versions;
use display::{Palette, Row, Tone, absolute, clean};

pub fn run(config_path: &str) {
    let palette = Palette::detect();
    let mut tips = Vec::new();
    println!("{}", palette.paint("Ox diagnostics", Tone::Heading));
    let lua = Lua::new();
    if let Err(e) = external::setup(&lua) {
        tips.push(format!("Check plugin API initialisation: {e}"));
    }
    let releases = external::get(
        &lua,
        "https://api.github.com/repos/curlpipe/ox/releases?per_page=10",
    );
    let releases_ok = versions::editor(palette, &releases, &mut tips);
    println!(
        "Platform: {} {} ({})",
        env::consts::OS,
        env::consts::ARCH,
        os_version()
    );
    palette.heading("Running binary and PATH");
    binary(&mut tips);
    palette.heading("Terminal");
    terminal();
    if io::stdout().is_terminal() && env::var("TERM").as_deref() == Ok("dumb") {
        tips.push("Use a terminal with cursor and colour support.".into());
    }
    palette.heading("Configuration");
    let source = match shellexpand::full(config_path) {
        Ok(path) => {
            println!("Config: {}", absolute(Path::new(path.as_ref())));
            match fs::read_to_string(path.as_ref()) {
                Ok(source) => {
                    println!("Present and readable");
                    Some(source)
                }
                Err(e) => {
                    if e.kind() == io::ErrorKind::NotFound {
                        println!("Missing configuration file");
                        tips.push("Check your -c path or run ox --config-assist to create the default config.".into());
                    } else {
                        println!("Cannot read configuration: {e}");
                        tips.push(
                            "Check the config file's read permissions and UTF-8 encoding.".into(),
                        );
                    }
                    None
                }
            }
        }
        Err(e) => {
            println!("Cannot expand {config_path:?}: {e}");
            tips.push("Check environment variables in the config path.".into());
            None
        }
    };
    let source = source.as_deref().unwrap_or_else(|| {
        println!("Inspecting bundled defaults");
        config::DEFAULT_CONFIG
    });
    match syntax(&lua, source) {
        Ok(()) => println!("Lua syntax: {}", palette.paint("OK", Tone::Good)),
        Err(e) => {
            println!("Lua syntax error: {e}");
            tips.push(format!("Fix the configuration error: {e}"));
        }
    }
    palette.heading("External tools and plugin APIs");
    if let Err(e) = plugins(&lua, source, palette, releases_ok, &mut tips) {
        tips.push(format!("Investigate the plugin check failure: {e:?}"));
    }
    palette.heading("Recommendations");
    if tips.is_empty() {
        println!("No issues detected.");
    }
    for tip in tips {
        println!("  • {tip}");
    }
}

fn syntax(lua: &Lua, source: &str) -> Result<(), String> {
    lua.load(source)
        .set_mode(mlua::ChunkMode::Text)
        .set_name("script")
        .into_function()
        .map(drop)
        .map_err(|e| clean(&e.to_string()))
}
fn os_version() -> String {
    #[cfg(target_os = "linux")]
    if let Ok(info) = fs::read_to_string("/etc/os-release") {
        if let Some(name) = info.lines().find_map(|s| s.strip_prefix("PRETTY_NAME=")) {
            return name.trim_matches('"').to_owned();
        }
    }
    #[cfg(windows)]
    let output = Command::new(system_tool("cmd.exe"))
        .args(["/d", "/c", "ver"])
        .output();
    #[cfg(target_os = "macos")]
    let output = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output();
    #[cfg(not(any(windows, target_os = "macos")))]
    let output = Command::new("uname").arg("-sr").output();
    output.ok().filter(|o| o.status.success()).map_or_else(
        || "version unknown".into(),
        |o| String::from_utf8_lossy(&o.stdout).trim().to_owned(),
    )
}

#[cfg(windows)]
fn system_tool(name: &str) -> PathBuf {
    PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join("System32")
        .join(name)
}

#[cfg(unix)]
fn execute_access(path: &Path) -> io::Result<()> {
    use nix::unistd::{AccessFlags, access};
    access(path, AccessFlags::X_OK).map_err(Into::into)
}

#[cfg(windows)]
fn execute_access(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_EXECUTE: u32 = 0x20;
    fs::OpenOptions::new()
        .access_mode(FILE_EXECUTE)
        .open(path)
        .map(drop)
}

fn binary(tips: &mut Vec<String>) {
    let current = env::current_exe();
    let mut paths = Vec::new();
    let name = format!("ox{}", env::consts::EXE_SUFFIX);
    if let Some(search) = env::var_os("PATH") {
        for dir in env::split_paths(&search) {
            let path = dir.join(&name);
            if path.is_file() && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    let canonical = current.as_ref().ok().and_then(|p| p.canonicalize().ok());
    let same = |path: &Path| {
        path.canonicalize()
            .is_ok_and(|p| Some(&p) == canonical.as_ref())
    };
    let mut first = None;
    for path in &paths {
        if execute_access(path).is_ok() {
            first = Some(path);
            break;
        }
    }
    if let Ok(path) = current {
        let state = match first {
            Some(p) if same(p) => "first on PATH",
            _ if paths.iter().any(|p| same(p)) => "on PATH",
            _ => "not on PATH",
        };
        println!("  • This installation: {} ({state})", absolute(&path));
        match execute_access(&path) {
            Ok(()) => println!("    Execute permission: OK"),
            Err(e) => tips.push(format!(
                "Check execute permissions for {}: {e}",
                absolute(&path)
            )),
        }
        #[cfg(unix)]
        if let Ok(metadata) = path.metadata() {
            use std::os::unix::fs::PermissionsExt;
            println!(
                "    Permissions: {:04o}",
                metadata.permissions().mode() & 0o7777
            );
        }
    } else {
        tips.push(
            "Cannot resolve the running binary. Check whether it was moved or deleted.".into(),
        );
    }
    for path in &paths {
        if same(path) {
            continue;
        }
        let state = match execute_access(path) {
            Err(e) => format!("cannot execute: {e}"),
            Ok(()) if Some(path) == first => "first on PATH".into(),
            Ok(()) => "on PATH".into(),
        };
        println!("  • Other installation: {} ({state})", absolute(path));
    }
    match first {
        None => tips.push(format!(
            "Add the folder containing an executable {name} to PATH."
        )),
        Some(p) if !same(p) => tips.push("Check which Ox installation comes first on PATH.".into()),
        _ => (),
    }
}
fn terminal() {
    println!(
        "TTY: stdin={} stdout={} stderr={}",
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        io::stderr().is_terminal()
    );
    match crossterm::terminal::size() {
        Ok((w, h)) if w > 0 && h > 0 => println!("Size: {w} columns x {h} rows"),
        _ => println!("Size: unavailable"),
    }
    let colours = match crossterm::style::available_color_count() {
        u16::MAX => "24-bit true colour".to_owned(),
        n => n.to_string(),
    };
    println!(
        "Estimated colours: {colours}; Ox true colour: {}",
        ui::supports_true_color()
    );
    for key in [
        "TERM",
        "COLORTERM",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "LC_ALL",
        "LC_CTYPE",
        "LANG",
    ] {
        if let Ok(value) = env::var(key) {
            println!("{key}={value:?}");
        } else if key == "TERM" {
            println!("TERM unset");
        }
    }
    for (key, label) in [
        ("WT_SESSION", "Windows Terminal"),
        ("TMUX", "tmux"),
        ("STY", "screen"),
        ("SSH_CONNECTION", "SSH"),
        ("WSL_DISTRO_NAME", "WSL"),
        ("NO_COLOR", "NO_COLOR"),
    ] {
        if env::var_os(key).is_some() {
            println!("{label} detected");
        }
    }
}

fn plugin_manager(lua: &Lua) -> mlua::Result<Table> {
    let globals = lua.globals();
    globals.set("commands", lua.create_table()?)?;
    lua.load(config::PLUGIN_MANAGER).exec()?;
    globals.get::<Table>("plugin_manager")
}

fn inventory(
    manager: &Table,
    source: &str,
    tips: &mut Vec<String>,
) -> mlua::Result<(BTreeSet<String>, BTreeSet<String>, Vec<PathBuf>)> {
    let mut configured = BTreeSet::new();
    for line in source.lines() {
        if let Some(file) = manager.call_method::<Option<String>>("configured_file", line)? {
            configured.insert(file);
        }
    }
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut dirs = Vec::new();
    if let Some(home) = home {
        dirs.push(home.join(".config").join("ox"));
        #[cfg(windows)]
        dirs.push(home.join("ox"));
    } else {
        tips.push("Set HOME or USERPROFILE so Ox can locate your plugins.".into());
    }
    let mut files = configured.clone();
    for dir in &dirs {
        for prefix in ["", "themes"] {
            match fs::read_dir(dir.join(prefix)) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if entry.path().extension().is_some_and(|ext| ext == "lua")
                            && entry.path().is_file()
                        {
                            files.insert(if prefix.is_empty() {
                                name
                            } else {
                                format!("{prefix}/{name}")
                            });
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => tips.push(format!(
                    "Check read access to {}: {e}",
                    absolute(&dir.join(prefix))
                )),
            }
        }
    }

    Ok((files, configured, dirs))
}

fn plugins(
    lua: &Lua,
    source: &str,
    palette: Palette,
    releases_ok: bool,
    tips: &mut Vec<String>,
) -> mlua::Result<()> {
    let manager = plugin_manager(lua)?;
    let (files, configured, dirs) = inventory(&manager, source, tips)?;
    let active = configured
        .iter()
        .filter(|file| Path::new(file).is_file() || dirs.iter().any(|d| d.join(file).is_file()))
        .cloned()
        .collect();
    let online = external::check(lua, source, &active, releases_ok, tips);
    palette.heading("Plugins");
    let start = Instant::now();
    let mut rows = Vec::new();
    let mut disk = Vec::new();
    for file in files {
        let label = clean(&file);
        if !configured.contains(&file) {
            disk.push(label.clone());
        }
        let path = std::iter::once(PathBuf::from(&file))
            .chain(dirs.iter().map(|d| d.join(&file)))
            .find(|p| p.is_file());
        let (origin, code) = if let Some(path) = path {
            let code = fs::read_to_string(&path)
                .map_err(|e| {
                    tips.push(format!(
                        "Check read access and UTF-8 encoding for {}: {e}",
                        absolute(&path)
                    ));
                })
                .ok();
            (absolute(&path), code)
        } else if let Some((_, code)) = config::BUILTINS.iter().find(|(name, _)| *name == file) {
            ("built in".into(), Some((*code).to_owned()))
        } else {
            tips.push(format!(
                "Restore {label} or remove its load_plugin call from your config."
            ));
            ("missing or inaccessible".into(), None)
        };
        let mut local = None;
        let (valid, syntax_tone) = if let Some(code) = code {
            for line in code.lines().take(10) {
                local = manager.call_method::<Option<String>>("version_marker", line)?;
                if local.is_some() {
                    break;
                }
            }
            match syntax(lua, &code) {
                Ok(()) => ("Yes", Tone::Good),
                Err(e) => {
                    if configured.contains(&file) {
                        tips.push(format!("Fix {label}: {e}"));
                    }
                    ("No", Tone::Bad)
                }
            }
        } else {
            ("Unchecked", Tone::Plain)
        };
        let local = local.unwrap_or_else(|| "Unknown".into());
        let mut latest = None;
        if online
            && start.elapsed() < Duration::from_secs(10)
            && let Some(name) = repository_name(&file)
        {
            latest = manager
                .call_method::<Option<String>>("latest_version", name)
                .unwrap_or_default();
        }
        let latest = latest.unwrap_or_else(|| "Unavailable".into());
        let version = versions::plugin(&local, &latest);
        if configured.contains(&file) && matches!(version, Tone::Bad | Tone::Warn) {
            if origin == "built in" {
                tips.push(format!("Install the latest {label} plugin."));
            } else {
                tips.push(format!("Update {label} with 'plugin update'."));
            }
        }
        rows.push(Row {
            cells: [label, origin, local, latest, valid.into()],
            version,
            syntax: syntax_tone,
        });
    }
    let columns = crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w));
    println!("{}", display::layout(&rows, columns, palette));
    if !disk.is_empty() {
        println!("\nOn disk only: {}", disk.join(", "));
    }
    Ok(())
}

fn repository_name(file: &str) -> Option<&str> {
    let name = file.strip_suffix(".lua")?;
    let base = name.strip_prefix("themes/").unwrap_or(name);
    (!base.is_empty()
        && base
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
    .then_some(name)
}
