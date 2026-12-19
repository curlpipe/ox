/// For dealing with colours in the configuration file
use crate::error::{OxError, Result};
use crate::ui::{rgb_to_xterm256, supports_true_color};
use crossterm::style::Color as CColor;
use mlua::prelude::*;

use super::issue_warning;

// A palette entry has one name in Rust, Lua and the default theme.
macro_rules! palette {
    ($($name:ident: $default:expr),* $(,)?) => {
        #[derive(Debug, Clone)]
        pub struct Colors {
            $(pub $name: Color,)*
        }

        impl Default for Colors {
            fn default() -> Self {
                Self { $($name: $default,)* }
            }
        }

        impl LuaUserData for Colors {
            fn add_fields<F: LuaUserDataFields<Self>>(fields: &mut F) {
                $(
                    fields.add_field_method_get(stringify!($name), |lua, this| {
                        this.$name.to_lua(lua)
                    });
                    fields.add_field_method_set(stringify!($name), |_, this, value| {
                        this.$name = Color::from_lua(value);
                        Ok(())
                    });
                )*
                legacy_file_tree_fields(fields);
            }
        }
    };
}

// Legacy colors.file_tree_* names share the plugin's theme table.
fn legacy_file_tree_fields<F: LuaUserDataFields<Colors>>(fields: &mut F) {
    fn theme(lua: &Lua) -> LuaResult<LuaTable> {
        lua.globals().get::<LuaTable>("file_tree")?.get("theme")
    }
    for key in [
        "fg", "bg", "selection_fg", "selection_bg", "red", "orange", "yellow",
        "green", "lightblue", "darkblue", "purple", "pink", "brown", "grey",
    ] {
        let name = format!("file_tree_{key}");
        fields.add_field_method_get(&name, move |lua, _| theme(lua)?.get::<LuaValue>(key));
        fields.add_field_method_set(name, move |lua, _, value: LuaValue| theme(lua)?.set(key, value));
    }
}

palette! {
    editor_bg: Color::Rgb(41, 41, 61),
    editor_fg: Color::Rgb(255, 255, 255),

    status_bg: Color::Rgb(59, 59, 84),
    status_fg: Color::Rgb(35, 240, 144),

    highlight: Color::Rgb(35, 240, 144),

    line_number_fg: Color::Rgb(65, 65, 98),
    line_number_bg: Color::Rgb(41, 41, 61),

    tab_active_fg: Color::Rgb(255, 255, 255),
    tab_active_bg: Color::Rgb(41, 41, 61),
    tab_inactive_fg: Color::Rgb(255, 255, 255),
    tab_inactive_bg: Color::Rgb(59, 59, 84),

    split_bg: Color::Rgb(41, 41, 61),
    split_fg: Color::Rgb(255, 255, 255),

    info_bg: Color::Rgb(41, 41, 61),
    info_fg: Color::Rgb(99, 162, 255),
    warning_bg: Color::Rgb(41, 41, 61),
    warning_fg: Color::Rgb(255, 182, 99),
    error_bg: Color::Rgb(41, 41, 61),
    error_fg: Color::Rgb(255, 100, 100),

    selection_fg: Color::Rgb(255, 255, 255),
    selection_bg: Color::Rgb(59, 59, 130),

}

// Retain the original representation for Lua reads, even when the terminal
// needs a lower-colour approximation for display.
#[derive(Debug, Clone)]
pub enum Color {
    Rgb(u8, u8, u8),
    Hex(String),
    Ansi(u8),
    Named(&'static str, CColor),
}

const NAMES: &[(&str, CColor)] = &[
    ("black", CColor::Black),
    ("darkgrey", CColor::DarkGrey),
    ("red", CColor::Red),
    ("darkred", CColor::DarkRed),
    ("green", CColor::Green),
    ("darkgreen", CColor::DarkGreen),
    ("yellow", CColor::Yellow),
    ("darkyellow", CColor::DarkYellow),
    ("blue", CColor::Blue),
    ("darkblue", CColor::DarkBlue),
    ("magenta", CColor::Magenta),
    ("darkmagenta", CColor::DarkMagenta),
    ("cyan", CColor::Cyan),
    ("darkcyan", CColor::DarkCyan),
    ("white", CColor::White),
    ("grey", CColor::Grey),
    ("transparent", CColor::Reset),
];

impl Color {
    /// Configuration errors remain warnings. A widget must reject bad options
    /// before changing any state, so it uses the checked conversion below.
    pub fn from_lua(value: LuaValue) -> Self {
        Self::parse(value, false).unwrap_or_else(|err| {
            issue_warning(&err.to_string());
            Self::Named("transparent", CColor::Reset)
        })
    }

    pub fn widget(value: LuaValue) -> LuaResult<CColor> {
        Self::parse(value, true)?
            .to_color()
            .map_err(|e| LuaError::runtime(e.to_string()))
    }

    fn parse(value: LuaValue, strict: bool) -> LuaResult<Self> {
        match value {
            LuaValue::String(s) => {
                let name = s.to_str()?;
                if let Some(&(key, colour)) = NAMES.iter().find(|(key, _)| *key == &*name) {
                    return Ok(Self::Named(key, colour));
                }
                if strict && (name.len() != 7 || !name.starts_with('#')) {
                    return Err(LuaError::runtime("expected a colour name or #RRGGBB"));
                }
                Ok(Self::Hex(name.to_string()))
            }
            LuaValue::Integer(n) => match u8::try_from(n) {
                Ok(code) => Ok(Self::Ansi(code)),
                Err(_) if strict => Err(LuaError::runtime("expected an ANSI index in 0..=255")),
                Err(_) => {
                    issue_warning(
                        "ANSI colour codes must be between 0-255 inclusively, defaulting to black",
                    );
                    Ok(Self::Ansi(0))
                }
            },
            LuaValue::Table(t) => {
                if t.raw_len() != 3 {
                    return Err(LuaError::runtime("expected three RGB channels"));
                }
                if strict {
                    for item in t.pairs::<LuaValue, LuaValue>() {
                        if !matches!(
                            item?,
                            (LuaValue::Integer(1..=3), LuaValue::Integer(0..=255))
                        ) {
                            return Err(LuaError::runtime("expected RGB integers in 0..=255"));
                        }
                    }
                }
                // Do not pop values: plugins often share one palette table.
                let channel = |i: i64| match t.raw_get::<u8>(i) {
                    Err(_) if !strict => {
                        issue_warning("Invalid RGB channel, expected a number between 0 and 255");
                        Ok(255)
                    }
                    result => result,
                };
                Ok(Self::Rgb(channel(1)?, channel(2)?, channel(3)?))
            }
            _ => Err(LuaError::runtime("invalid colour value")),
        }
    }

    fn to_lua(&self, lua: &Lua) -> LuaResult<LuaValue> {
        match self {
            Self::Named(name, _) => name.into_lua(lua),
            Self::Hex(hex) => hex.as_str().into_lua(lua),
            Self::Rgb(r, g, b) => [*r, *g, *b].into_lua(lua),
            Self::Ansi(code) => code.into_lua(lua),
        }
    }

    pub fn to_color(&self) -> Result<CColor> {
        let (r, g, b) = match self {
            Self::Named(_, colour) => return Ok(*colour),
            Self::Ansi(code) => return Ok(CColor::AnsiValue(*code)),
            Self::Rgb(r, g, b) => (*r, *g, *b),
            Self::Hex(hex) => {
                let digits = hex.trim_start_matches('#');
                let rgb = u32::from_str_radix(digits, 16)
                    .ok()
                    .filter(|_| digits.len() == 6 && !digits.starts_with('+'))
                    .ok_or_else(|| OxError::Config {
                        msg: "Invalid hex colour, expected #RRGGBB".into(),
                    })?;
                let [_, r, g, b] = rgb.to_be_bytes();
                (r, g, b)
            }
        };
        Ok(if supports_true_color() {
            CColor::Rgb { r, g, b }
        } else {
            CColor::AnsiValue(rgb_to_xterm256(r, g, b))
        })
    }
}
