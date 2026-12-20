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
mod fonts;
mod versions;
use display::{Palette, Row, Tone, absolute, clean};

/// Finish shares the local checks with --diagnose. Never print over the
/// running editor, contact GitHub or execute a user's configuration here.
pub fn setup_warnings(source: &str) -> Vec<String> {
    let mut tips = Vec::new();
    binary(&mut tips, |_| {});
    terminal(&mut tips, |_| {});
    fonts::detect().recommend(source, &mut tips);
    let lua = Lua::new();
    if let Err(error) = syntax(&lua, source) {
        tips.push(format!("Fix the configuration error: {error}"));
    }
    let check = |tips: &mut Vec<String>| -> mlua::Result<()> {
        config::setup_worker(&lua)?;
        let manager = plugin_manager(&lua)?;
        let (_, configured, dirs) = inventory(&manager, source, tips)?;
        external::requirements(&configured, tips);
        for file in configured {
            let (_, code, location) = plugin_source(&file, true, &dirs, None, tips);
            if matches!(location, Location::Missing) {
                tips.push(format!("Check the installation of {}.", clean(&file)));
            }
            inspect_plugin(&lua, &manager, code, &clean(&file), true, tips)?;
        }
        Ok(())
    };
    if let Err(error) = check(&mut tips) {
        tips.push(format!("Could not check plugins: {error}"));
    }
    tips
}

pub fn run(config_path: &str) {
    let palette = Palette::detect();
    let mut tips = Vec::new();
    println!("{}", palette.paint("Ox diagnostics", Tone::Heading));
    let lua = Lua::new();
    if let Err(e) = config::setup_worker(&lua) {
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
    binary(&mut tips, |line| println!("{line}"));
    palette.heading("Terminal");
    terminal(&mut tips, |line| println!("{line}"));
    let fonts = fonts::detect();
    fonts.report();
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
    fonts.recommend(source, &mut tips);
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
        .set_mode(mlua::chunk::ChunkMode::Text)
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

fn binary(tips: &mut Vec<String>, log: impl Fn(std::fmt::Arguments)) {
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
        log(format_args!(
            "  • This installation: {} ({state})",
            absolute(&path)
        ));
        match execute_access(&path) {
            Ok(()) => log(format_args!("    Execute permission: OK")),
            Err(e) => tips.push(format!(
                "Check execute permissions for {}: {e}",
                absolute(&path)
            )),
        }
        #[cfg(unix)]
        if let Ok(metadata) = path.metadata() {
            use std::os::unix::fs::PermissionsExt;
            log(format_args!(
                "    Permissions: {:04o}",
                metadata.permissions().mode() & 0o7777
            ));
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
        log(format_args!(
            "  • Other installation: {} ({state})",
            absolute(path)
        ));
    }
    match first {
        None => tips.push(format!(
            "Add the folder containing an executable {name} to PATH."
        )),
        Some(p) if !same(p) => tips.push(format!(
            "Running 'ox' selects {}. Put the intended installation first on PATH.",
            absolute(p)
        )),
        _ => (),
    }
}

fn terminal(tips: &mut Vec<String>, log: impl Fn(std::fmt::Arguments)) {
    log(format_args!(
        "TTY: stdin={} stdout={} stderr={}",
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        io::stderr().is_terminal()
    ));
    match crossterm::terminal::size() {
        Ok((w, h)) if w > 0 && h > 0 => log(format_args!("Size: {w} columns x {h} rows")),
        _ => {
            log(format_args!("Size: unavailable"));
            if io::stdout().is_terminal() {
                tips.push(
                    "Resize the terminal and rerun 'ox --diagnose' to check its dimensions.".into(),
                );
            }
        }
    }
    let colours = match crossterm::style::available_color_count() {
        u16::MAX => "24-bit true colour".to_owned(),
        n => n.to_string(),
    };
    log(format_args!(
        "Estimated colours: {colours}; Ox true colour: {}",
        ui::supports_true_color()
    ));
    for key in [
        "COLORTERM",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "LC_ALL",
        "LC_CTYPE",
        "LANG",
    ] {
        if let Ok(value) = env::var(key) {
            log(format_args!("{key}={value:?}"));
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
            log(format_args!("{label} detected"));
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
    if configured.contains("emmet.lua") && !configured.contains("autoindent.lua") {
        tips.push("Enable autoindent.lua for emmet.lua.".into());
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

#[derive(PartialEq, Eq)]
enum Location {
    Managed,
    Local,
    Builtin,
    Missing,
}

fn plugin_source(
    file: &str,
    enabled: bool,
    dirs: &[PathBuf],
    plugin_dir: Option<&Path>,
    tips: &mut Vec<String>,
) -> (String, Option<String>, Location) {
    let mut copies = std::iter::once(PathBuf::from(file))
        .chain(dirs.iter().map(|d| d.join(file)))
        .filter(|p| p.is_file());
    let path = copies.next();
    if let Some(first) = &path
        && enabled
        && let Some(other) = copies.find(|p| p.canonicalize().ok() != first.canonicalize().ok())
    {
        tips.push(format!(
            "Ox loads {} before {}. Keep the intended copy of {} first.",
            absolute(first),
            absolute(&other),
            clean(file)
        ));
    }

    if let Some(path) = path {
        let location = if plugin_dir.is_some_and(|d| {
            path.canonicalize()
                .is_ok_and(|actual| Some(actual) == d.join(file).canonicalize().ok())
        }) {
            Location::Managed
        } else {
            Location::Local
        };
        let code = fs::read_to_string(&path)
            .map_err(|e| {
                tips.push(format!(
                    "Check read access and UTF-8 encoding for {}: {e}",
                    absolute(&path)
                ));
            })
            .ok();
        (absolute(&path), code, location)
    } else if let Some((_, code)) = config::BUILTINS.iter().find(|(name, _)| *name == file) {
        (
            "built in".into(),
            Some((*code).to_owned()),
            Location::Builtin,
        )
    } else {
        ("missing or inaccessible".into(), None, Location::Missing)
    }
}

fn inspect_plugin(
    lua: &Lua,
    manager: &Table,
    code: Option<String>,
    label: &str,
    enabled: bool,
    tips: &mut Vec<String>,
) -> mlua::Result<(String, &'static str, Tone)> {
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
                if enabled {
                    tips.push(format!("Fix {label}: {e}"));
                }
                ("No", Tone::Bad)
            }
        }
    } else {
        ("Unchecked", Tone::Plain)
    };
    let local = local.unwrap_or_else(|| "Unknown".into());

    Ok((local, valid, syntax_tone))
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
    let mut outdated = false;
    let mut unchecked = false;
    let mut outside_manager = false;
    let plugin_dir = lua
        .globals()
        .get::<String>("plugin_path")
        .ok()
        .map(PathBuf::from);
    for file in files {
        let enabled = configured.contains(&file);
        let label = clean(&file);
        if !enabled {
            disk.push(label.clone());
        }
        let (origin, code, location) =
            plugin_source(&file, enabled, &dirs, plugin_dir.as_deref(), tips);
        let (local, valid, syntax_tone) =
            inspect_plugin(lua, &manager, code, &label, enabled, tips)?;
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
        if location == Location::Missing {
            if let Some(name) = repository_name(&file)
                && latest != "Unavailable"
            {
                tips.push(format!(
                    "Run 'plugin install {name}' in Ox to restore {label}."
                ));
            } else {
                tips.push(format!(
                    "Restore {label} or remove its load_plugin call from your config."
                ));
            }
        } else if enabled && matches!(version, Tone::Bad | Tone::Warn) {
            outdated = true;
            outside_manager |= location != Location::Managed || file.contains('/');
        } else if enabled
            && location == Location::Managed
            && !file.contains('/')
            && valid == "Yes"
            && (local == "Unknown" || latest == "Unavailable")
        {
            unchecked = true;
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
        let commands: Vec<_> = disk
            .iter()
            .filter_map(|file| repository_name(file))
            .map(|name| format!("'plugin install {name}'"))
            .collect();
        if !commands.is_empty() {
            tips.push(format!(
                "To re-enable a downloaded plugin in Ox, run its command: {}.",
                commands.join(", ")
            ));
        }
    }
    if outdated {
        let mut tip = String::from("Update plugins with 'plugin update' in Ox.");
        if outside_manager {
            tip.push_str(" This covers enabled plugins in the plugin manager's directory only.");
        }
        tips.push(tip);
    } else if unchecked {
        let when = if online { "" } else { " when back online" };
        tips.push(format!(
            "Run 'plugin update' in Ox{when} to check for updates."
        ));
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
