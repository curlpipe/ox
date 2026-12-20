use kaolinite::utils::width;
use std::{
    env,
    io::{self, IsTerminal},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Good,
    Warn,
    Bad,
    Plain,
}

#[derive(Clone, Copy)]
pub enum Palette {
    Rgb,
    Basic,
    Plain,
}

impl Palette {
    pub fn detect() -> Self {
        if !io::stdout().is_terminal()
            || env::var_os("NO_COLOR").is_some()
            || env::var("TERM").as_deref() == Ok("dumb")
        {
            Self::Plain
        } else if crossterm::style::available_color_count() == u16::MAX
            || crate::ui::supports_true_color()
        {
            Self::Rgb
        } else {
            Self::Basic
        }
    }

    pub fn paint(self, value: &str, tone: Tone) -> String {
        let (basic, rgb) = match tone {
            Tone::Heading => ("1;36", "1;38;2;94;200;240"),
            Tone::Good => ("32", "38;2;70;190;116"),
            Tone::Warn => ("33", "38;2;235;184;43"),
            Tone::Bad => ("31", "38;2;240;84;84"),
            Tone::Plain => return value.to_owned(),
        };
        let code = match self {
            Self::Rgb => rgb,
            Self::Basic => basic,
            Self::Plain => return value.to_owned(),
        };
        format!("\x1b[{code}m{value}\x1b[0m")
    }

    pub fn heading(self, name: &str) {
        println!("\n{}", self.paint(name, Tone::Heading));
    }
}

pub fn clean(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .collect()
}

pub fn absolute(path: &Path) -> String {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let text = clean(&full.to_string_lossy());
    #[cfg(windows)]
    let text = text.replace('\\', "/");
    #[cfg(windows)]
    let text = if let Some(unc) = text.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else {
        text.strip_prefix("//?/").unwrap_or(&text).to_owned()
    };
    text
}

const LABELS: [&str; 5] = [
    "Plugin",
    "Source",
    "Current Version",
    "Latest Version",
    "Valid Syntax",
];

pub struct Row {
    pub cells: [String; 5],
    pub version: Tone,
    pub syntax: Tone,
}

pub fn layout(rows: &[Row], columns: usize, palette: Palette) -> String {
    if rows.is_empty() {
        return "No plugins found".into();
    }
    let mut widths = LABELS.map(|s| width(s, 4));
    for row in rows {
        for (w, cell) in widths.iter_mut().zip(&row.cells) {
            *w = (*w).max(width(cell, 4));
        }
    }
    let wide = widths.iter().sum::<usize>() + 2 * (LABELS.len() - 1) <= columns;
    let mut lines = Vec::new();
    let padded = |i: usize, cell: &str, tone| {
        let pad = if i == 4 {
            0
        } else {
            widths[i] - width(cell, 4)
        };
        format!("{}{}", palette.paint(cell, tone), " ".repeat(pad))
    };
    if wide {
        lines.push(
            LABELS
                .iter()
                .enumerate()
                .map(|(i, s)| padded(i, s, Tone::Heading))
                .collect::<Vec<_>>()
                .join("  "),
        );
    }
    for row in rows {
        let tones = [
            Tone::Plain,
            Tone::Plain,
            row.version,
            Tone::Plain,
            row.syntax,
        ];
        if wide {
            lines.push(
                row.cells
                    .iter()
                    .enumerate()
                    .map(|(i, s)| padded(i, s, tones[i]))
                    .collect::<Vec<_>>()
                    .join("  "),
            );
        } else {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            for (i, cell) in row.cells.iter().enumerate() {
                lines.push(format!(
                    "{:<16} {}",
                    LABELS[i],
                    palette.paint(cell, tones[i])
                ));
            }
        }
    }
    lines.join("\n")
}
