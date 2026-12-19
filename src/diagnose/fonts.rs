use super::clean;
use std::process::Command;

pub enum Fonts {
    Found(String),
    NotDetected,
    Unknown,
}

impl Fonts {
    pub fn report(&self) {
        match self {
            Self::Found(name) => println!("Nerd Fonts: installed ({name})"),
            Self::NotDetected => println!("Nerd Fonts: none detected"),
            Self::Unknown => println!("Nerd Fonts: unable to check"),
        }
    }

    pub fn recommend(&self, config: &str, tips: &mut Vec<String>) {
        if matches!(self, Self::Found(_)) {
            return;
        }
        let icons = config.lines().map(str::trim_start).any(|line| {
            !line.starts_with("--")
                && (line.contains("{icon}")
                    || line.split_once('=').is_some_and(|(key, value)| {
                        matches!(key.trim(), "icons" | "file_tree.icons")
                            && value.trim_start().starts_with("true")
                    }))
        });
        if icons {
            let action = match self {
                Self::NotDetected => "install and select",
                _ => "select",
            };
            tips.push(format!(
                "If icons are missing, {action} a Nerd Font in your terminal."
            ));
        }
    }
}

// A terminal may be remote or use its own font settings. Only check the host.
pub fn detect() -> Fonts {
    let mut result = Fonts::Unknown;
    let pattern = regex::Regex::new(r"(?i)nerd[ _-]*fonts?|\bNF[MP]?\b").unwrap();
    for mut command in font_queries() {
        let Ok(output) = command.output() else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        result = Fonts::NotDetected;
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if pattern.is_match(line) {
                let name = line
                    .split("REG_")
                    .next()
                    .unwrap_or(line)
                    .trim()
                    .trim_end_matches("(TrueType)")
                    .trim_end_matches("(OpenType)")
                    .trim_end_matches(':')
                    .trim();
                return Fonts::Found(clean(name));
            }
        }
    }
    result
}

#[cfg(windows)]
fn font_queries() -> Vec<Command> {
    ["HKCU", "HKLM"]
        .into_iter()
        .map(|root| {
            let mut command = Command::new(super::system_tool("reg.exe"));
            command.arg("query").arg(format!(
                r"{root}\Software\Microsoft\Windows NT\CurrentVersion\Fonts"
            ));
            command
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn font_queries() -> Vec<Command> {
    let mut command = Command::new("/usr/sbin/system_profiler");
    command.arg("SPFontsDataType");
    vec![command]
}

#[cfg(not(any(windows, target_os = "macos")))]
fn font_queries() -> Vec<Command> {
    let mut command = Command::new("fc-list");
    command.arg("--format=%{family}\n");
    vec![command]
}
