use super::{
    VERSION,
    display::{Palette, Tone},
};

fn version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.trim_start_matches('v').split('.');
    let numbers = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ];
    parts.next().is_none().then_some(numbers)
}

// Only inspect fields directly on a release. Skip nested assets and quoted
// text (including escaped quotes and braces in release notes).
fn releases(body: &str) -> Vec<[u64; 3]> {
    let tokens = regex::Regex::new(r#""(?:\\.|[^"\\])*"|[{}\[\]:]|true|false"#).unwrap();
    let mut tokens = tokens.find_iter(body).map(|m| m.as_str()).peekable();
    let mut versions = Vec::new();
    let mut depth = 0;
    let mut tag = None;
    let mut published = false;
    let mut stable = false;
    while let Some(token) = tokens.next() {
        match token {
            "{" | "[" => depth += 1,
            "}" | "]" => {
                if depth == 2 && token == "}" {
                    if published && stable {
                        versions.extend(tag);
                    }
                    (tag, published, stable) = (None, false, false);
                }
                depth -= 1;
            }
            key if depth == 2 && tokens.peek() == Some(&":") => {
                tokens.next();
                match key {
                    "\"tag_name\"" => {
                        tag = tokens.next().and_then(|s| version(s.trim_matches('"')));
                    }
                    "\"draft\"" => published = tokens.next() == Some("false"),
                    "\"prerelease\"" => stable = tokens.next() == Some("false"),
                    _ => (),
                }
            }
            _ => (),
        }
    }
    versions.sort_unstable();
    versions.dedup();
    versions.reverse();
    versions
}

fn status(current: &str, releases: &[[u64; 3]]) -> (Tone, &'static str) {
    let (Some(local), Some(latest)) = (version(current), releases.first()) else {
        return (Tone::Plain, "version check unavailable");
    };
    match local.cmp(latest) {
        std::cmp::Ordering::Equal => (Tone::Good, "up to date"),
        std::cmp::Ordering::Greater => (Tone::Plain, "ahead of latest release"),
        std::cmp::Ordering::Less if releases.get(1).is_some_and(|v| *v > local) => {
            (Tone::Bad, "at least two releases behind")
        }
        std::cmp::Ordering::Less => (Tone::Warn, "one release behind"),
    }
}

pub fn editor(palette: Palette, body: &str, tips: &mut Vec<String>) -> bool {
    let versions = releases(body);
    let (tone, state) = status(VERSION, &versions);
    let latest = versions.first().map_or_else(
        || "unavailable".to_owned(),
        |[a, b, c]| format!("{a}.{b}.{c}"),
    );
    println!("Ox {}  ({state})", palette.paint(VERSION, tone));
    println!("Latest Ox release: {latest}");
    if matches!(tone, Tone::Warn | Tone::Bad) {
        tips.push(format!("Update Ox to {latest}."));
    }
    !versions.is_empty()
}

// Plugin headers expose only major.minor, without a release history.
pub fn plugin(local: &str, latest: &str) -> Tone {
    let (Some(a), Some(b)) = (version(local), version(latest)) else {
        return Tone::Plain;
    };
    if a == b {
        return Tone::Good;
    }
    if a > b {
        return Tone::Plain;
    }
    let i = (0..3).find(|&i| a[i] != b[i]).unwrap_or(2);
    if b[i] - a[i] > 1 || b[i + 1..].iter().any(|&n| n > 0) {
        Tone::Bad
    } else {
        Tone::Warn
    }
}
