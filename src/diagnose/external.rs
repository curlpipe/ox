use super::{Palette, Tone, absolute, clean, execute_access};
use mlua::{Lua, ObjectLike, Table};
use std::{collections::BTreeSet, env, path::PathBuf};

// Only fixed GitHub endpoints are passed to the shell-based networking API.
pub fn get(lua: &Lua, url: &str) -> String {
    lua.globals()
        .get::<Table>("http")
        .and_then(|http| http.call_function::<String>("get", url))
        .unwrap_or_default()
}

fn find(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    #[cfg(windows)]
    let suffixes = [".exe", ".cmd", ".bat"];
    #[cfg(not(windows))]
    let suffixes = [""];
    env::split_paths(&path).find_map(|dir| {
        suffixes
            .iter()
            .map(|suffix| dir.join(format!("{name}{suffix}")))
            .find(|p| p.is_file() && execute_access(p).is_ok())
    })
}

#[cfg(unix)]
fn path_check(name: &str) -> bool {
    if let Some(path) = find(name) {
        println!("  {name}: {}", absolute(&path));
        true
    } else {
        println!("  {name}: not on PATH");
        false
    }
}

fn report(name: &str, ok: bool) {
    let palette = Palette::detect();
    let state = if ok {
        palette.paint("OK", Tone::Good)
    } else {
        palette.paint("Failed", Tone::Bad)
    };
    println!("  {name}: {state}");
}

fn output(shell: &Table, args: &[&str]) -> Option<String> {
    let (stdout, status, stderr) = shell
        .call_method::<(String, i32, String)>("output", args.to_vec())
        .ok()?;
    (status == 0).then_some(if stdout.is_empty() { stderr } else { stdout })
}

// Probe the exact executable we found on PATH, including Python's python3 fallback.
fn binary(shell: &Table, names: &[&str], prefix: &str) -> Option<PathBuf> {
    let mut failures = Vec::new();
    for name in names {
        let Some(path) = find(name) else { continue };
        let version = path
            .to_str()
            .and_then(|exe| output(shell, &[exe, "--version"]));
        if let Some(number) = version
            .as_deref()
            .and_then(|s| s.strip_prefix(prefix))
            .and_then(|s| s.split_whitespace().next())
            .filter(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        {
            report(
                &format!("{name} {}  {}", clean(number), absolute(&path)),
                true,
            );
            return Some(path);
        }
        failures.push(absolute(&path));
    }
    if failures.is_empty() {
        println!("  {}: not on PATH", names.join(" or "));
    } else {
        for path in failures {
            report(&format!("{path} --version"), false);
        }
    }
    None
}

fn helper(lua: &Lua, file: &str, script: &str, supported: bool, tips: &mut Vec<String>) {
    let Ok(dir) = lua.globals().get::<String>("plugin_path") else {
        return;
    };
    let path = PathBuf::from(dir).join(script);
    let status = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() > 0 && std::fs::File::open(&path).is_ok() => "OK",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "not written",
        _ => "empty or unreadable",
    };
    println!("  {file} helper: {} ({status})", absolute(&path));
    if supported && status != "OK" {
        tips.push(format!(
            "Check that {file} can write {script} in the plugin directory."
        ));
    }
}

const PYTHON_PLUGINS: [(&str, &str, &str, Option<&str>); 3] = [
    ("emmet.lua", "emmet", "py-emmet", Some("oxemmet.py")),
    ("live_html.lua", "flask", "Flask", Some("livehtml.py")),
    ("discord_rpc.lua", "discordrpc", "discord-rpc", None),
];

// Setup can check PATH before installation. Leave command execution and
// module imports to the full diagnostic report.
pub fn requirements(configured: &BTreeSet<String>, tips: &mut Vec<String>) {
    if configured.contains("git.lua") && find("git").is_none() {
        tips.push("Add Git to PATH for git.lua.".into());
    }
    if find("curl").is_none() {
        tips.push("Add curl to PATH for plugin networking.".into());
    }
    for (file, ..) in PYTHON_PLUGINS {
        if !configured.contains(file) {
            continue;
        }
        if cfg!(windows) && file != "emmet.lua" {
            tips.push(format!(
                "{file}: background processes are unsupported on Windows."
            ));
        } else if find("python").is_none()
            && (file == "discord_rpc.lua" || find("python3").is_none())
        {
            tips.push(format!("Check Python on PATH for {file}."));
        }
    }
}

fn python(lua: &Lua, shell: &Table, configured: &BTreeSet<String>, tips: &mut Vec<String>) {
    let python = binary(shell, &["python", "python3"], "Python ");
    for (file, module, package, script) in PYTHON_PLUGINS {
        if !configured.contains(file) {
            continue;
        }
        let supported = !cfg!(windows) || file == "emmet.lua";
        if !supported {
            println!("  {file}: background processes are unsupported on Windows");
            if script.is_none() {
                continue;
            }
        }
        if let Some(script) = script {
            helper(lua, file, script, supported, tips);
        }
        let Some(exe) = python.as_ref().and_then(|p| p.to_str()) else {
            println!("  {file} Python module {module}: unchecked");
            if supported {
                tips.push(format!("Check Python on PATH for {file}."));
            }
            continue;
        };
        if file == "discord_rpc.lua" && find("python").is_none() {
            tips.push("Make python available on PATH for discord_rpc.lua.".into());
        }
        // Check the helpers' imports without loading third-party code.
        let standard = match file {
            "emmet.lua" => "sys re",
            "live_html.lua" => "logging queue time sys os",
            _ => "",
        };
        let probe = "import sys
sys.path = [p for p in sys.path if p]
import importlib.util
for name in [sys.argv[1]] + sys.argv[2].split():
    print(name, importlib.util.find_spec(name) is not None)";
        let label = format!("{file} Python module {module}");
        let Some(result) = output(shell, &[exe, "-c", probe, module, standard]) else {
            println!("  {label}: unchecked");
            if supported {
                tips.push(format!("Check the Python environment for {file}."));
            }
            continue;
        };
        let present = |name: &str| {
            result
                .lines()
                .any(|line| line.strip_suffix(" True") == Some(name))
        };
        if supported || present(module) {
            report(&label, present(module));
        } else {
            println!("  {label}: missing");
        }
        if supported && !present(module) {
            tips.push(format!("Install {package} for {file}."));
        }
        let missing: Vec<_> = standard
            .split_whitespace()
            .filter(|name| !present(name))
            .collect();
        if !missing.is_empty() {
            println!(
                "  {file} missing Python standard modules: {}",
                missing.join(", ")
            );
            if supported {
                tips.push(format!("Check the Python standard library for {file}."));
            }
        }
    }
}

#[cfg(unix)]
fn terminal_shell(source: &str, tips: &mut Vec<String>) {
    let pattern =
        regex::Regex::new(r#"(?m)^\s*terminal\.shell\s*=\s*["'](bash|dash|fish|zsh)["']"#).unwrap();
    let name = pattern
        .captures_iter(source)
        .last()
        .and_then(|c| c.get(1))
        .map_or("bash", |m| m.as_str());
    println!("Integrated terminal");
    if !path_check(name) {
        tips.push(format!("Install {name} or change terminal.shell."));
    }
    #[cfg(target_os = "linux")]
    {
        let pty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/ptmx");
        report("Pseudo-terminal access", pty.is_ok());
        if pty.is_err() {
            tips.push("Check access to /dev/ptmx for the integrated terminal.".into());
        }
    }
}

pub fn check(
    lua: &Lua,
    source: &str,
    configured: &BTreeSet<String>,
    releases_ok: bool,
    tips: &mut Vec<String>,
) -> bool {
    #[cfg(unix)]
    terminal_shell(source, tips);
    #[cfg(windows)]
    let _ = source;
    println!("Plugin commands");
    let Ok(shell) = lua.globals().get::<Table>("shell") else {
        println!("  Shell API unavailable");
        return false;
    };
    let run = shell
        .call_method::<i32>("run", "echo ox")
        .is_ok_and(|s| s == 0);
    let capture = shell
        .call_method::<String>("output", "echo ox")
        .is_ok_and(|s| s.trim() == "ox");
    report("shell:run", run);
    report("shell:output", capture);
    #[cfg(windows)]
    println!("  shell:spawn: unsupported on Windows");
    #[cfg(unix)]
    {
        let spawned = shell
            .call_method::<String>("spawn", ":")
            .is_ok_and(|pid| pid.parse::<u32>().is_ok());
        report("shell:spawn", spawned);
        if !spawned && capture {
            tips.push("Check background command support in /bin/sh.".into());
        }
    }
    if !run || !capture {
        let interpreter = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        tips.push(format!("Check that {interpreter} can run commands."));
    }
    println!("External tools");
    let curl = binary(&shell, &["curl"], "curl ").is_some();
    let git = binary(&shell, &["git"], "git version ").is_some();
    if !git && configured.contains("git.lua") {
        tips.push("Add Git to PATH for git.lua.".into());
    }
    python(lua, &shell, configured, tips);
    println!("Plugin networking");
    report("http.get (api.github.com)", releases_ok);
    let raw = get(
        lua,
        "https://raw.githubusercontent.com/curlpipe/ox/refs/heads/master/Cargo.toml",
    );
    let raw_ok = raw.contains("[package]") && raw.contains("name = \"ox\"");
    report("http.get (raw.githubusercontent.com)", raw_ok);
    if !curl && !raw_ok && !releases_ok {
        tips.push("Add curl to PATH for plugin networking.".into());
    } else if capture {
        match (releases_ok, raw_ok) {
            (false, false) => tips.push("Check HTTPS access to GitHub.".into()),
            (false, true) => tips.push("Check access to api.github.com for Ox releases.".into()),
            (true, false) => {
                tips.push("Check access to raw.githubusercontent.com for plugins.".into());
            }
            _ => (),
        }
    }
    raw_ok
}
