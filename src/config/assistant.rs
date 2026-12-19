//! Inline setup prompts. Only the current list uses cursor movement.
//! Setup runs before the editor and never switches to the alternate screen.
use super::{Colors, PLUGIN_MANAGER, SyntaxHighlighting};
use crate::Result;
use crossterm::{
    cursor::{Hide, MoveDown, MoveTo, MoveToColumn, MoveUp, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    queue,
    style::{Color, ResetColor, SetBackgroundColor as Bg, SetForegroundColor as Fg},
    terminal::{self, Clear, ClearType},
};
use mlua::{Lua, ObjectLike, Table};
use std::fs;
use std::io::{self, IsTerminal, Write};

pub enum Outcome {
    StartEditor,
    Exit,
}

const VERSION: &str = env!("CARGO_PKG_VERSION");
macro_rules! themes {
    ($($name:literal),*) => {
        &[("default", ""), $(($name, include_str!(concat!("../../plugins/themes/", $name, ".lua")))),*]
    };
}
const THEMES: &[(&str, &str)] = themes!("tropical", "galaxy", "transparent", "default16", "omni");
const PLUGINS: &[(&str, &str)] = &[
    ("autoindent", "Indents new lines automatically"),
    ("pairs", "Closes brackets and quotes"),
    ("quickcomment", "Comments or uncomments lines"),
    ("file_tree", "Browses and manages project files"),
    ("emmet", "Expands shortcuts into HTML"),
    ("live_html", "Previews HTML as you edit"),
    ("discord_rpc", "Shows Ox activity on Discord"),
    ("git", "Shows diffs and commits changes"),
    ("pomodoro", "Times work sessions and breaks"),
    ("todo", "Checks off tasks in .todo files"),
    ("typing_speed", "Displays your typing speed"),
    ("update_notification", "Alerts you to new Ox releases"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Start,
    Theme,
    Choice,
    Number,
    Plugins,
    Sections,
    Review,
    Finish,
}
use Kind::{Choice, Finish, Number, Plugins, Review, Sections, Start, Theme};

// The short descriptions also fit below the menu on narrow terminals.
const SECTIONS: &[(&str, &str)] = &[
    ("Indentation", "Tabs or spaces and columns per indent"),
    ("UI layout", "Lines, tabs, wrap, welcome, file tree"),
    ("Mouse and scrolling", "Mouse support and lines per scroll"),
    ("Icons", "Nerd Font and language icons"),
    ("Done", "Review the configuration before saving"),
];

enum Action {
    Select(usize),
    Back,
    Quit,
    Skip,
}

struct Prompt {
    title: &'static str,
    kind: Kind,
    choices: Vec<String>,
    checked: Vec<bool>,
    index: usize,
}

impl Prompt {
    fn new(title: &'static str, kind: Kind, labels: &[&str]) -> Self {
        Self {
            title,
            kind,
            choices: labels.iter().map(ToString::to_string).collect(),
            checked: match kind {
                Plugins => labels.iter().map(|name| builtin(name)).collect(),
                _ => Vec::new(),
            },
            index: 0,
        }
    }
    fn toggle(title: &'static str, default: bool) -> Self {
        Self {
            index: usize::from(!default),
            ..Self::new(title, Choice, &["Yes", "No"])
        }
    }
    fn number(title: &'static str, min: usize, max: usize, default: usize) -> Self {
        Self {
            title,
            kind: Number,
            checked: Vec::new(),
            choices: (min..=max).map(|i| i.to_string()).collect(),
            index: default - min,
        }
    }
    fn selected(&self) -> Vec<&str> {
        self.choices.iter().zip(&self.checked)
            .filter_map(|(name, checked)| checked.then_some(name.as_str()))
            .collect()
    }

    fn label(&self, i: usize) -> String {
        let name = &self.choices[i];
        let Some(&checked) = self.checked.get(i) else { return name.clone() };
        let check = if checked { "[x]" } else { "[ ]" };
        let marker = if builtin(name) { "*" } else { "" };
        format!("{check} {:20} {}", format!("{name}{marker}"), PLUGINS[i].1)
    }

    fn value(&self) -> &str {
        &self.choices[self.index]
    }
    fn yes(&self) -> bool {
        self.index == 0
    }
}

struct Setup {
    interactive: bool,
    color: bool,
    samples: Vec<String>,
}

impl Setup {
    fn tint(&self, color: Color, text: impl std::fmt::Display) -> String {
        if self.color {
            format!("{}{text}{ResetColor}", Fg(color))
        } else {
            text.to_string()
        }
    }
    fn warn(&self, message: impl std::fmt::Display) {
        println!("{}", self.tint(Color::Yellow, message));
    }
}

fn builtin(name: &str) -> bool {
    super::BUILTINS
        .iter()
        .any(|(file, _)| file.strip_suffix(".lua") == Some(name))
}

fn welcome(ui: &Setup, existing: bool) {
    println!("{}\n", ui.tint(Color::Cyan, format!("Ox {VERSION} Setup")));
    if existing {
        ui.warn("Your existing config file will be backed up\n");
    } else {
        println!(
            "Thank you for installing Ox
We noticed you don't have a configuration file.
This set-up process will help you customise and configure Ox.
This way, you'll have a better user experience out of the box.
"
        );
    }
    println!(
        "Welcome to the configuration assistant for the Ox Editor.
This is a tool that will help get Ox set up for you.
It will take no more than 3 minutes and the config assistant will not show again after set-up.
You can always re-access this tool using `ox --config-assist`
"
    );
}
pub fn run(path: &str, existing: Option<&str>) -> Result<Outcome> {
    let path =
        shellexpand::full(path).map_or_else(|_| path.to_owned(), std::borrow::Cow::into_owned);
    #[cfg(windows)]
    let path = path.replace('/', "\\");
    let interactive = io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var("TERM").as_deref() != Ok("dumb");
    let color = interactive && std::env::var_os("NO_COLOR").is_none();
    let mut ui = Setup {
        interactive,
        color,
        samples: Vec::new(),
    };
    if interactive {
        crossterm::execute!(io::stdout(), Clear(ClearType::All), MoveTo(0, 0))?;
    }
    if color {
        for &(name, source) in THEMES {
            ui.samples.push(sample(name, source)?);
        }
    }
    welcome(&ui, existing.is_some());
    configure(&ui, &path, existing)
}

fn configure(ui: &Setup, path: &str, existing: Option<&str>) -> Result<Outcome> {
    let mut start = Prompt::new("Configure Ox?", Start, &["Yes", "No"]);
    let names: Vec<_> = THEMES.iter().map(|t| t.0).collect();
    let mut theme = Prompt::new("Colour theme", Theme, &names);
    let mut indent = Prompt::new("Indentation", Choice, &["tabs", "spaces"]);
    let mut width = Prompt::number("Columns per indent", 1, 32, 4);
    let mut numbers = Prompt::toggle("Show line numbers?", true);
    let mut left = Prompt::number("Padding before line numbers", 0, 12, 1);
    let mut right = Prompt::number("Padding after line numbers", 0, 12, 1);
    let mut tabs = Prompt::toggle("Show the tab bar?", true);
    let mut separators = Prompt::toggle("Show separators between tabs?", true);
    let mut greeting = Prompt::toggle("Show the welcome message?", true);
    let mut mouse = Prompt::toggle("Enable mouse support?", true);
    let mut scroll = Prompt::number("Lines per scroll", 1, 7, 4);
    let mut wrap = Prompt::toggle("Wrap cursor across lines?", true);
    let mut icons = Prompt::toggle("Enable Nerd Font icons?", true);
    let mut tree_side = Prompt::new("File tree side", Choice, &["left", "right"]);
    let mut sidebar_width = Prompt::new(
        "File tree width (columns or %)", Choice, &["30", "20", "40", "20%", "25%", "30%", "40%"]
    );
    let mut hidden = Prompt::toggle("Show hidden files in the tree?", true);
    let mut focus = Prompt::toggle("Move focus to the opened file?", true);
    let mut tree = Prompt::toggle("Show icons in the file tree?", true);
    let mut languages = Prompt::toggle("Use language-specific file icons?", true);
    let names: Vec<_> = PLUGINS.iter().map(|p| p.0).collect();
    let mut plugins = Prompt::new("Plugins (* enabled by default)", Plugins, &names);
    let labels: Vec<_> = SECTIONS.iter().map(|s| s.0).collect();
    let mut sections = Prompt::new("Customise settings", Sections, &labels);
    let mut completed = [false; 4];
    let mut review = Prompt::new(
        "Would you like to write the configuration file?",
        Review,
        &["Save & open", "Cancel"],
    );

    // Only the chosen group follows the menu. Rebuild its questions after
    // each answer so Back and revisiting a group retain earlier choices.
    let mut step = 0;
    let data = loop {
        let file_tree = plugins.selected().contains(&"file_tree");
        let padding = numbers.yes();
        let separate = tabs.yes();
        let scrolling = mouse.yes();
        let use_icons = icons.yes();
        let tree_icons = file_tree && use_icons && tree.yes();
        let section = sections.index;
        let mut order = vec![&mut start, &mut theme, &mut plugins, &mut sections];
        let menu = order.len() - 1;
        match section {
            0 => order.extend([&mut indent, &mut width]),
            1 => {
                order.push(&mut numbers);
                if padding {
                    order.extend([&mut left, &mut right]);
                }
                order.push(&mut tabs);
                order.extend(separate.then_some(&mut separators));
                order.extend([&mut greeting, &mut wrap]);
                if file_tree {
                    order.extend([&mut tree_side, &mut sidebar_width, &mut hidden, &mut focus]);
                }
            }
            2 => {
                order.push(&mut mouse);
                order.extend(scrolling.then_some(&mut scroll));
            }
            3 => {
                order.push(&mut icons);
                order.extend((file_tree && use_icons).then_some(&mut tree));
                order.extend(tree_icons.then_some(&mut languages));
            }
            _ => order.push(&mut review),
        }
        if step == order.len() {
            completed[section] = true;
            step = menu;
            continue;
        }
        let prompt = &mut *order[step];
        if prompt.kind == Review {
            println!("\nConfig will be written to: {path}");
        }
        match prompt.ask(ui)? {
            Action::Quit => return Ok(Outcome::Exit),
            Action::Skip => return Ok(Outcome::StartEditor),
            Action::Back => {
                step = step.saturating_sub(1);
                continue;
            }
            Action::Select(i) => prompt.index = i,
        }
        match prompt.kind {
            Start if !prompt.yes() => return Ok(Outcome::StartEditor),
            Review if !prompt.yes() => return Ok(Outcome::Exit),
            Review => {
                let [edit_indent, layout, pointer, edit_icons] = completed;
                let use_icons = !edit_icons || icons.yes();
                let tree_icons = file_tree && use_icons && (!edit_icons || tree.yes());
                let selected = plugins.selected();
                let mut lines = vec![format!(
                    "-- Configuration generated for Ox {VERSION} by the configuration assistant\n"
                )];
                // Keep the theme's tree colours with the plugin that uses them.
                let mut tree_theme = String::new();
                for line in THEMES[theme.index].1.lines() {
                    if let Some(colour) = line.strip_prefix("file_tree.theme.") {
                        tree_theme.push_str(&format!("        {colour},\n"));
                    } else {
                        lines.push(format!("{line}\n"));
                    }
                }
                // Omitted groups inherit Ox's defaults, even after going Back.
                if edit_indent {
                    lines.push(format!(
                        "\ndocument.indentation = {:?}\ndocument.tab_width = {}\n",
                        indent.value(), width.value()
                    ));
                }
                if layout {
                    lines.extend([
                        "\n-- Editor layout\n".to_owned(),
                        format!("line_numbers.enabled = {}\n", numbers.yes()),
                        format!("line_numbers.padding_left = {}\n", left.value()),
                        format!("line_numbers.padding_right = {}\n", right.value()),
                        format!("tab_line.enabled = {}\n", tabs.yes()),
                        format!("tab_line.separators = {}\n", separators.yes()),
                        format!("greeting_message.enabled = {}\n", greeting.yes()),
                        format!("document.wrap_cursor = {}\n", wrap.yes()),
                    ]);
                }
                lines.push(format!("\nterminal.mouse_enabled = {}\n", !pointer || mouse.yes()));
                if pointer && scrolling {
                    lines.push(format!("terminal.scroll_amount = {}\n", scroll.value()));
                }
                append_plugins(&mut lines, &selected, use_icons);
                if file_tree {
                    lines.push("\nfile_tree = {\n".to_owned());
                    if layout {
                        let size = sidebar_width.value();
                        let size = if size.ends_with('%') { format!("{size:?}") } else { size.to_owned() };
                        lines.extend([
                            format!("    side = {:?},\n", tree_side.value()),
                            format!("    size = {size},\n"),
                            format!("    show_hidden = {},\n", hidden.yes()),
                            format!("    move_focus_to_file = {},\n", focus.yes()),
                        ]);
                    }
                    lines.push(format!("    icons = {tree_icons},\n"));
                    if edit_icons && tree_icons {
                        lines.push(format!("    language_icons = {},\n", languages.yes()));
                    }
                    if !tree_theme.is_empty() {
                        lines.push(format!("    theme = {{\n{tree_theme}    }},\n"));
                    }
                    lines.push("}\n".to_owned());
                }
                let data = lines.concat();
                if let Err(err) = save(path, existing, &data, &selected) {
                    ui.warn(format!("Could not save: {err}"));
                    continue;
                }
                break data;
            }
            _ => (),
        }
        if prompt.kind != Sections {
            prompt.confirm(ui);
        }
        step += 1;
    };
    finish_setup(ui, path, &data)
}

fn finish_setup(ui: &Setup, path: &str, data: &str) -> Result<Outcome> {
    let mut finish = Prompt::new("Ready?", Finish, &["Open Ox", "Quit"]);
    println!("  Saved  {}", ui.tint(Color::Green, path));
    for warning in crate::diagnose::setup_warnings(data) {
        ui.warn(format!("! {warning}"));
    }
    println!(
        "Configuration file was successfully generated.

Just a few things before you go:

See the documentation here: https://github.com/curlpipe/ox/wiki
Report any bugs or request new features here: https://github.com/curlpipe/ox/issues/new/choose

Remember: You can press [Ctrl + H] when you are in the editor to reveal a help message to get started

I hope you enjoy your Ox experience
"
    );
    Ok(match finish.ask(ui)? {
        Action::Select(0) | Action::Skip => Outcome::StartEditor,
        _ => Outcome::Exit,
    })
}

fn append_plugins(data: &mut Vec<String>, plugins: &[&str], icons: bool) {
    let git = plugins.contains(&"git");
    let speed = plugins.contains(&"typing_speed");
    let timer = plugins.contains(&"pomodoro");
    let icon = if icons { "{icon} " } else { "" };
    if icons || git {
        let status = if git { " {git_status}" } else { "" };
        data.push(format!(
            "tab_line.format = \"  {icon}{{file_name}}{{modified}}{status}  \"\n"
        ));
    }
    if icons || git || speed || timer {
        let mut left = format!("  {{file_name}}{{modified}}  |  {icon}{{file_type}}  |");
        let mut right = String::from("|  {cursor_y} / {line_count}  {cursor_x}  ");
        if timer {
            left += "  {pomodoro_show}  |";
        }
        if git {
            right.insert_str(0, "|  {git_branch}  ");
        }
        if speed {
            right.insert_str(0, "|  {typing_speed_show}  ");
        }
        data.push(format!("status_line.parts = {{{left:?}, {right:?}}}\n"));
    }
    data.push("\n-- Plugins\n".to_owned());
    for name in plugins {
        data.push(format!("load_plugin(\"{name}.lua\")\n"));
    }
    if git && icons {
        data.push("git = { icons = true }\n".to_owned());
    }
}

fn save(path: &str, existing: Option<&str>, data: &str, plugins: &[&str]) -> Result<()> {
    // Validate without executing the config. Use Ox's installer for missing plugins.
    let lua = Lua::new();
    lua.load(data).into_function()?;
    let check = || -> io::Result<()> {
        match fs::read_to_string(path) {
            Ok(text) if Some(text.as_str()) == existing => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound && existing.is_none() => Ok(()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Err(io::Error::other(
                "Configuration changed on disk. Restart setup.",
            )),
        }
    };
    check()?;
    super::setup_worker(&lua)?;
    lua.globals().set("commands", lua.create_table()?)?;
    lua.load(PLUGIN_MANAGER).exec()?;
    let manager: Table = lua.globals().get("plugin_manager")?;
    let mut missing = Vec::new();
    for &name in plugins {
        if !manager.call_method::<bool>("plugin_downloaded", name)? {
            missing.push(name);
        }
    }
    for (i, &name) in missing.iter().enumerate() {
        println!("[{}/{}] Downloading {name}.lua ...", i + 1, missing.len());
        if let Some(err) = manager.call_method::<Option<String>>("download_plugin", name)? {
            return Err(io::Error::other(format!("{name}: {err}")).into());
        }
    }

    // Finish writing before moving the original, and never reuse a stale temp file.
    let tmp = format!("{path}.new");
    let mut file = fs::File::create_new(&tmp)?;
    let commit = || -> io::Result<()> {
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        drop(file);
        check()?;
        let mut backup = format!("{path}-backup");
        if existing.is_some() {
            let mut n = 1;
            while std::path::Path::new(&backup).try_exists()? {
                n += 1;
                backup = format!("{path}-backup-{n}");
            }
            fs::rename(path, &backup)?;
        }
        if let Err(e) = fs::rename(&tmp, path) {
            if existing.is_some() {
                fs::rename(&backup, path)?;
            }
            return Err(e);
        }
        if existing.is_some() {
            println!("Backup: {backup}");
        }
        Ok(())
    };
    if let Err(e) = commit() {
        let _ = fs::remove_file(tmp);
        return Err(e.into());
    }
    Ok(())
}
// Use the actual bundled themes. Partial themes inherit Ox's defaults.
fn sample(name: &str, source: &str) -> Result<String> {
    let lua = Lua::new();
    let colors = lua.create_userdata(Colors::default())?;
    let syntax = lua.create_userdata(SyntaxHighlighting::default())?;
    lua.globals().set("colors", colors.clone())?;
    lua.globals().set("syntax", syntax.clone())?;
    lua.load("file_tree = { theme = {} }").exec()?;
    lua.load(source).exec()?;
    let pair = |fg: &super::Color, bg: &super::Color| -> Result<String> {
        Ok(format!("{}{}", Fg(fg.to_color()?), Bg(bg.to_color()?)))
    };
    let col = colors.borrow::<Colors>()?;
    let editor = pair(&col.editor_fg, &col.editor_bg)?;
    let reset = ResetColor;
    let active_tab = pair(&col.tab_active_fg, &col.tab_active_bg)?;
    let inactive_tab = pair(&col.tab_inactive_fg, &col.tab_inactive_bg)?;
    let line_number = pair(&col.line_number_fg, &col.line_number_bg)?;
    let status_line = pair(&col.status_fg, &col.status_bg)?;
    let error = pair(&col.error_fg, &col.error_bg)?;
    let warning = pair(&col.warning_fg, &col.warning_bg)?;
    let info = pair(&col.info_fg, &col.info_bg)?;
    // Gather syntax highlighting colours
    let syn = syntax.borrow::<SyntaxHighlighting>()?;
    // Bind each preview token to its matching Ox syntax colour.
    macro_rules! tokens {
        ($($name:ident),*) => {
            $(let $name = Fg(syn.get_theme(stringify!($name))?);)*
        };
    }
    tokens!(
        string, comment, digit, keyword, character, function, block, namespace, header, operator,
        boolean, reference, tag, heading, link, bold, italic, insertion, deletion
    );
    let type_syn = Fg(syn.get_theme("type")?);
    let macro_syn = Fg(syn.get_theme("macro")?);
    let struct_syn = Fg(syn.get_theme("struct")?);
    // Render the preview
    let name = format!("  {name}  ");
    Ok(format!("{name:─^47}
{editor}┌─────────────────────────────────────────────┐{reset}
{editor}│{inactive_tab}  Inactive Tab  |{active_tab}  Active Tab  {inactive_tab}|             {editor}│{reset}
{editor}│{line_number}   1 │{editor}{function}print{editor}({string}\"hello\" {operator}+ {digit}3 {operator}+ {boolean}true {operator}+ {character}'c'{editor});       │{reset}
{editor}│{line_number}   2 │{editor}{keyword}let {editor}var{operator}: {type_syn}Type {operator}= {reference}&{struct_syn}Object{editor}({namespace}name::space{editor});  │{reset}
{editor}│{line_number}   3 │{editor}{tag}<html></html> {comment}// Comment{editor}               │{reset}
{editor}│{line_number}   4 │{editor}{header}import {editor}random;                         │{reset}
{editor}│{line_number}   5 │{editor}{macro_syn}macro!{editor}();   {insertion}+ insertion   {deletion}- deletion   {editor}│{reset}
{editor}│{line_number}   6 │{editor}{heading}# Title {italic}*italic* {bold}**bold** {block}`code`{editor}       │{reset}
{editor}│{line_number}   7 │{editor}{link}[link](example.com){editor}                    │{reset}
{editor}│{status_line}  Status Line                                {editor}│{reset}
{editor}│{error}      Error    {warning}   Warning   {info}   Information   {editor}│{reset}
{editor}└─────────────────────────────────────────────┘{reset}"))
}

struct RawMode;
impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = crossterm::execute!(io::stdout(), Show);
        let _ = terminal::disable_raw_mode();
    }
}

impl Prompt {
    fn confirm(&self, ui: &Setup) {
        let names;
        let answer = if self.checked.is_empty() {
            self.value()
        } else {
            names = self.selected().join(", ");
            if names.is_empty() { "none" } else { &names }
        };
        println!("  {}  {}", self.title, ui.tint(Color::Green, answer));
    }

    fn rows(&self, ui: &Setup, index: usize, width: u16, height: u16) -> (Vec<String>, bool) {
        let n = self.choices.len();
        let columns = usize::from(width - 1);
        let detailed = matches!(self.kind, Start | Theme | Review | Finish);
        let hint = if detailed {
            "[Up] & [Down] to choose option\r\n[Enter] to select\r\n[Esc] to quit"
        } else if !self.checked.is_empty() {
            "[Up]/[Down] move  [Space] toggle\r\n[Enter] done  [B] back  [Esc] quit"
        } else {
            "[Up]/[Down] pick  [Enter] OK  [B] back"
        };
        // Reserve space for the title, shortcuts and blank lines. The preview
        // replaces the list while the arrows cycle through the same choices.
        let compact = self.kind == Sections && columns < 62;
        let extra = hint.lines().count() + if detailed { 2 } else { usize::from(compact) };
        let available = usize::from(height) - extra - 1;
        let preview = self.kind == Theme
            && ui.color
            && columns >= 47
            && ui.samples[index].lines().count() <= available;
        let count = if preview {
            ui.samples[index].lines().count()
        } else {
            n.min(available)
                .min(if self.kind == Number { 5 } else { 12 })
        };
        let mut rows = vec![ui.tint(
            Color::Cyan,
            format!("? {:.limit$}", self.title, limit = columns - 2),
        )];
        if detailed {
            rows.push(String::new());
        }
        if preview {
            rows.extend(ui.samples[index].lines().map(str::to_owned));
        } else {
            let first = index.saturating_sub(count / 2).min(n - count);
            for i in first..first + count {
                let choice = if self.kind == Sections && !compact {
                    format!("{:<21} {}", self.choices[i], SECTIONS[i].1)
                } else {
                    self.label(i)
                };
                let label = format!("{:.limit$}", choice, limit = columns - 2);
                rows.push(if i == index {
                    ui.tint(Color::Green, format!("> {label}"))
                } else {
                    format!("  {label}")
                });
            }
        }
        if detailed {
            rows.push(String::new());
        }
        if compact {
            rows.push(SECTIONS[index].1.to_owned());
        }
        rows.extend(
            hint.lines()
                .map(|line| ui.tint(Color::Blue, line.to_owned())),
        );

        (rows, preview)
    }

    fn ask(&mut self, ui: &Setup) -> io::Result<Action> {
        let mut index = self.index;
        if !ui.interactive
            || !matches!(terminal::size(), Ok((40.., 9..)))
            || terminal::enable_raw_mode().is_err()
        {
            return self.plain(index);
        }
        let raw_mode = RawMode;
        let mut out = io::BufWriter::new(io::stdout().lock());
        queue!(out, Hide)?;
        let n = self.choices.len();
        let mut previous = Vec::new();
        let (mut width, mut height) = terminal::size()?;
        loop {
            if width < 40 || height < 9 {
                drop(out);
                drop(raw_mode);
                return self.plain(index);
            }
            let (rows, preview) = self.rows(ui, index, width, height);
            // Print new prompts once. Keep the cursor on the last hint between
            // updates and overwrite only changed lines, without a blank frame.
            if previous.is_empty() {
                write!(out, "{}", rows.join("\r\n"))?;
            } else {
                for (i, (old, new)) in previous.iter().zip(&rows).enumerate() {
                    if old != new {
                        let up = u16::try_from(rows.len() - 1 - i).expect("row within terminal");
                        queue!(out, MoveToColumn(0), MoveUp(up))?;
                        write!(out, "{new}")?;
                        queue!(out, Clear(ClearType::UntilNewLine), MoveDown(up))?;
                    }
                }
            }
            previous = rows;
            out.flush()?;
            let action = match event::read()? {
                Event::Resize(w, h) => {
                    (width, height) = (w, h);
                    None
                }
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    match key.code {
                        KeyCode::Esc => Some(Action::Quit),
                        KeyCode::Char('c') if ctrl => Some(Action::Quit),
                        KeyCode::Char('q') if ctrl => Some(Action::Skip),
                        KeyCode::Char('b' | 'B') if self.kind != Finish => Some(Action::Back),
                        KeyCode::Up | KeyCode::Left => {
                            index = (index + n - 1) % n;
                            continue;
                        }
                        KeyCode::Down | KeyCode::Right => {
                            index = (index + 1) % n;
                            continue;
                        }
                        KeyCode::Char(' ') if !self.checked.is_empty() => {
                            self.checked[index] = !self.checked[index];
                            continue;
                        }
                        KeyCode::Enter => Some(Action::Select(index)),
                        _ => continue,
                    }
                }
                _ => continue,
            };
            // Leave the chosen theme in scrollback, removing just its shortcuts.
            let rewind = if preview && matches!(action, Some(Action::Select(_))) {
                3
            } else {
                previous.len() - 1
            };
            queue!(
                out,
                MoveToColumn(0),
                MoveUp(u16::try_from(rewind).expect("prompt fits terminal")),
                Clear(ClearType::FromCursorDown)
            )?;
            if let Some(answer) = action {
                return Ok(answer);
            }
            previous.clear();
        }
    }

    fn plain(&mut self, index: usize) -> io::Result<Action> {
        println!("? {}", self.title);
        let numeric = self.kind == Number;
        if !numeric {
            for i in 0..self.choices.len() {
                if self.kind == Sections {
                    println!("  {}. {:<21} {}", i + 1, self.choices[i], SECTIONS[i].1);
                } else {
                    println!("  {}. {}", i + 1, self.label(i));
                }
            }
        }
        loop {
            match self.kind {
                Plugins => print!("Number to toggle, [Enter] to finish, [B] back, [Q] quit > "),
                Finish | Start => print!("Number [1], [Q] quit > "),
                Number => print!(
                    "{} to {} [{}], [B] back, [Q] quit > ",
                    self.choices[0],
                    self.choices[self.choices.len() - 1],
                    self.choices[index]
                ),
                _ => print!("Number [{}], [B] back, [Q] quit > ", index + 1),
            }
            io::stdout().flush()?;
            let mut line = String::new();
            if io::stdin().read_line(&mut line)? == 0 {
                return Ok(Action::Quit);
            }
            let answer = line.trim().to_ascii_lowercase();
            let choice = match answer.as_str() {
                "q" | "esc" => return Ok(Action::Quit),
                "b" if self.kind != Finish => return Ok(Action::Back),
                "" => return Ok(Action::Select(index)),
                s if numeric => self.choices.iter().position(|item| item == s),
                s => s.parse::<usize>().ok().and_then(|i| i.checked_sub(1)),
            };
            match choice.filter(|&i| i < self.choices.len()) {
                Some(i) if !self.checked.is_empty() => {
                    self.checked[i] = !self.checked[i];
                    println!("  {}. {}", i + 1, self.label(i));
                }
                Some(i) => return Ok(Action::Select(i)),
                None => println!("Please choose one of the listed options."),
            }
        }
    }
}
