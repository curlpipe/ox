/// Functions for rendering the UI
use crate::config::SyntaxHighlighting as SH;
use crate::editor::{FTParts, FileContainer, FileLayout};
use crate::error::{OxError, Result};
use crate::events::wait_for_event_hog;
use crate::ui::{key_event, size, Feedback};
#[cfg(not(target_os = "windows"))]
use crate::ui::{remove_ansi_codes, replace_reset, strip_escape_codes};
use crate::{config, display, handle_lua_error};
use crossterm::{
    event::{KeyCode as KCode, KeyModifiers as KMod},
    style::{Attribute, Color, SetAttribute, SetBackgroundColor as Bg, SetForegroundColor as Fg},
};
use kaolinite::utils::{file_or_dir, get_cwd, get_parent, list_dir, width, width_char, Loc, Size};
use mlua::Lua;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use synoptic::{trim_fit, Highlighter, TokOpt};

use super::Editor;

/// Render cache to store the results of any calculations during rendering
#[derive(Default)]
pub struct RenderCache {
    pub editor_area: crate::ui::Rect,
    split_rows: Vec<Vec<(usize, String)>>,
    pub greeting_message: (String, Vec<usize>),
    pub span: super::documents::Span,
    pub help_message: Vec<(bool, String)>,
    pub help_message_width: usize,
    pub help_message_span: Range<usize>,
    pub file_tree: FTParts,
    pub file_tree_selection: Option<usize>,
    pub file_tree_offset: usize,
    pub term_cursor: Option<Loc>,
    syntax_colors: HashMap<String, Fg>,
    #[cfg(not(target_os = "windows"))]
    terminal_viewports: HashMap<Vec<usize>, TerminalViewport>,
}

#[cfg(not(target_os = "windows"))]
struct TerminalViewport {
    lines: Vec<String>,
    input: String,
}

impl Editor {
    /// Update the render cache
    #[allow(clippy::range_plus_one)]
    pub fn update_render_cache(&mut self, lua: &Lua, size: Size) -> Result<()> {
        self.render_cache.syntax_colors.clear();
        #[cfg(not(target_os = "windows"))]
        self.render_cache.terminal_viewports.clear();
        // Calculate greeting message
        if config!(self.config, greeting_message).enabled && self.greet {
            self.render_cache.greeting_message = config!(self.config, greeting_message).render(lua);
        }
        // Calculate span
        self.split_frame(size);
        self.render_cache.split_rows = self.splits.raster(&config!(self.config, colors), &self.render_cache)?;
        // Calculate help message information
        let tab_width = config!(self.config, document).tab_width;
        self.render_cache.help_message = config!(self.config, help_message).render(lua);
        self.render_cache.help_message_width = self
            .render_cache
            .help_message
            .iter()
            .map(|(_, line)| width(line, tab_width))
            .max()
            .unwrap_or(0)
            + 5;
        let help_length = self.render_cache.help_message.len();
        let help_start = (size.h / 2).saturating_sub(help_length / 2) + 1;
        let help_end = help_start + help_length;
        self.render_cache.help_message_span = help_start..help_end + 1;
        // Calculate file tree display representation
        let fts = &config!(self.config, document).file_types;
        let ft_config = &config!(self.config, file_tree);
        if let Some(file_tree) = self.file_tree.as_ref() {
            let (files, sel) = file_tree.display(
                self.file_tree_selection.as_deref().unwrap_or_default(),
                fts,
                ft_config,
            );
            self.render_cache.file_tree = files;
            self.render_cache.file_tree_selection = sel;
            if let Some(selected) = sel {
                let offset = &mut self.render_cache.file_tree_offset;
                *offset = (*offset).min(selected);
                let height = self.render_cache.span.iter()
                    .find(|(ptr, _)| matches!(self.files.get_raw(ptr), Some(FileLayout::FileTree)))
                    .map_or(size.h, |(_, area)| area.h as usize);
                *offset = (*offset).max(selected.saturating_add(1).saturating_sub(height.max(1)));
            }
        }
        // Clear the terminal cursor position
        self.render_cache.term_cursor = None;
        Ok(())
    }

    /// Plugin rows are already sorted. Document leaves follow tree order, so
    /// each row consists of a plugin prefix, document panes and a plugin suffix.
    pub fn render_line(&mut self, y: usize, lua: &Lua, sh: &SH) -> Result<String> {
        let area = self.render_cache.editor_area;
        let parts = self.render_cache.split_rows.get(y).map_or(&[][..], Vec::as_slice);
        if !area.rows().contains(&y) {
            return Ok(parts.iter().map(|(_, text)| text.as_str()).collect());
        }
        let prefix = parts.partition_point(|(x, _)| *x < area.left());
        let mut result: String = parts[..prefix].iter().map(|(_, text)| text.as_str()).collect();
        let mut x = area.left();
        for i in 0..self.render_cache.span.len() {
            let (path, bounds) = &self.render_cache.span[i];
            if !bounds.rows().contains(&y) {
                continue;
            }
            let bounds = *bounds;
            self.render_gap(&mut result, y, x..bounds.left())?;
            let path = path.clone();
            let row = y - bounds.y as usize;
            let (w, h) = (bounds.w as usize, bounds.h as usize);
            let text = match self.files.get_raw(&path) {
                Some(FileLayout::FileTree) => self.render_file_tree(row, w)?,
                Some(FileLayout::Terminal(_)) => self.render_terminal(&path, row, w, h)?,
                _ if row == 0 && config!(self.config, tab_line).enabled => self.render_tab_line(&path, lua, w)?,
                _ if row + 1 == h => self.render_status_line(&path, lua, w)?,
                _ => self.render_file(&path, row.saturating_sub(self.push_down), Size { w, h }, sh)?,
            };
            result += &text;
            x = bounds.right();
        }
        self.render_gap(&mut result, y, x..area.right())?;
        if let Some(parts) = self.render_cache.split_rows.get(y) {
            for (_, text) in &parts[prefix..] {
                result += text;
            }
        }
        Ok(result)
    }

    fn render_gap(&self, out: &mut String, y: usize, columns: Range<usize>) -> Result<()> {
        if !columns.is_empty() {
            let colors = config!(self.config, colors);
            out.push_str(&format!("{}{}", Bg(colors.split_bg.to_color()?), Fg(colors.split_fg.to_color()?)));
            out.extend(columns.map(|x| self.splits.separator_at(x, y, &self.render_cache)));
        }
        Ok(())
    }

    /// Render a single frame of the editor in it's current state
    pub fn render(&mut self, lua: &Lua) -> Result<()> {
        // Determine if re-rendering is needed
        if !self.needs_rerender {
            return Ok(());
        }
        self.needs_rerender = false;
        // Get size information
        let size = size()?;
        let Size { w, mut h } = size;
        h = h.saturating_sub(1 + self.push_down);
        // Update the cache before rendering
        self.update_render_cache(lua, size)?;
        // Update the sizes of all tabs in each pane, including hidden tabs.
        for (ptr, bounds) in &self.render_cache.span {
            let Some((tabs, current)) = self.files.get_atom_mut(ptr) else {
                continue;
            };
            let height = (bounds.h as usize).saturating_sub(self.push_down + 1);
            let lines = config!(self.config, line_numbers);
            for file in tabs.iter_mut() {
                let gutter = lines.gutter(file.doc.len_lines());
                let viewport = Size { w: (bounds.w as usize).saturating_sub(gutter), h: height };
                if file.doc.size != viewport {
                    file.doc.size = viewport;
                    file.doc.bring_cursor_in_viewport();
                }
            }
            // Only the visible tab needs freshly prepared lines and syntax state.
            let Some(file) = tabs.get_mut(*current) else {
                continue;
            };
            file.doc.load_to(file.doc.offset.y + file.doc.size.h + 1);
            if self.active {
                Self::append_highlight(file);
            }
        }
        // Hide the cursor before rendering
        self.terminal.hide_cursor();
        // Render each line of the document
        let syntax = config!(self.config, syntax);
        for y in 0..size.h {
            let line = self.render_line(y, lua, &syntax)?;
            self.terminal.goto(0, y);
            self.terminal.push_rendered_row(&line);
        }
        // Render the feedback line
        self.render_feedback_line(w, h)?;
        // Move cursor to the correct location and perform render
        if let Some(Loc { x, y }) = self.cursor_position() {
            self.terminal.show_cursor();
            self.terminal.goto(x, y);
        }
        self.terminal.flush()?;
        Ok(())
    }

    /// Function to calculate the cursor's position on screen
    pub fn cursor_position(&self) -> Option<Loc> {
        if self.splits.active() {
            return self.splits.cursor();
        }
        let (_, area) = self.render_cache.span.iter().find(|(path, _)| path == &self.ptr)?;
        let local = match self.files.get_raw(&self.ptr)? {
            FileLayout::Terminal(_) => self.render_cache.term_cursor?,
            FileLayout::Atom(_, _) => {
                let cursor = self.try_doc()?.cursor_loc_in_screen()?;
                Loc::at(cursor.x + self.dent(), cursor.y + self.push_down)
            }
            _ => return None,
        };
        Some(Loc::at(area.left() + local.x, area.y as usize + local.y))
    }

    /// Render the lines of the document
    #[allow(clippy::similar_names, clippy::too_many_lines)]
    pub fn render_file(&mut self, ptr: &[usize], y: usize, size: Size, sh: &SH) -> Result<String> {
        let Size { mut w, h } = size;
        let mut result = String::new();
        // Get various information
        let colors = config!(self.config, colors);
        let editor_bg = Bg(colors.editor_bg.to_color()?);
        let editor_fg = Fg(colors.editor_fg.to_color()?);
        let line_number_bg = Bg(colors.line_number_bg.to_color()?);
        let line_number_fg = Fg(colors.line_number_fg.to_color()?);
        let selection_bg = Bg(colors.selection_bg.to_color()?);
        let selection_fg = Fg(colors.selection_fg.to_color()?);
        drop(colors);
        let underline = SetAttribute(Attribute::Underlined);
        let no_underline = SetAttribute(Attribute::NoUnderline);
        let tab_width = config!(self.config, document).tab_width;
        let line_numbers = config!(self.config, line_numbers);
        let line_numbers_enabled = line_numbers.enabled;
        let ln_pad_left = line_numbers.padding_left;
        let ln_pad_right = line_numbers.padding_right;
        drop(line_numbers);
        let fc = self.files.get(ptr).unwrap();
        let doc = &fc.doc;
        let selection = doc.selection_loc_bound_disp();
        let has_file = doc.file_name.is_none();
        // Refuse to render help message on splits - awkward edge case
        let help_message_here = config!(self.config, help_message).enabled
            && self.render_cache.help_message_span.contains(&y)
            && self.files.n_atoms() == 1
            && self.render_cache.help_message_width + self.dent() < w;
        // Render short of the help message
        let mut total_width = if help_message_here {
            self.render_cache.help_message_width
        } else {
            0
        };
        // Render the line numbers if enabled
        if line_numbers_enabled {
            let num = doc.line_number(y + doc.offset.y);
            let padding_left = " ".repeat(ln_pad_left);
            let padding_right = " ".repeat(ln_pad_right);
            result += &format!("{line_number_bg}{line_number_fg}{padding_left}{num}{padding_right}│{editor_fg}{editor_bg}");
            total_width += ln_pad_left + ln_pad_right + width(&num, tab_width) + 1;
        } else {
            result += &format!("{editor_fg}{editor_bg}");
        }
        w = w.saturating_sub(total_width);
        total_width = 0;
        // Render the body of the document if available
        let at_line = y + doc.offset.y;
        if let Some(line) = doc.lines.get(at_line) {
            // Reset the cache
            let mut cache_bg = editor_bg;
            let mut cache_fg = editor_fg;
            // Gather the tokens
            let tokens = fc.highlighter.line(at_line, line);
            let tokens = trim_fit(&tokens, doc.offset.x, w, tab_width);
            let mut x_disp = doc.offset.x;
            let mut x_char = doc.character_idx(&doc.offset);
            // Selection uses display columns, while secondary cursors use character indices.
            let selected_row = self.ptr == ptr
                && !doc.is_selection_empty()
                && (selection.0.y..=selection.1.y).contains(&at_line);
            let has_secondary_cursors = !doc.secondary_cursors.is_empty();
            for token in tokens {
                // Find out the text (and colour of that text)
                let (text, colour, feedback) =
                    Self::breakdown_token(token, sh, editor_fg, &mut self.render_cache.syntax_colors);
                if let Some(fb) = feedback {
                    self.feedback = fb;
                }
                // Emit the whole token unless character-level styling is needed.
                if !selected_row && !has_secondary_cursors {
                    if !text.is_empty() && cache_fg != colour {
                        result += &colour.to_string();
                        cache_fg = colour;
                    }
                    total_width += if text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
                        text.len()
                    } else {
                        text.chars().map(|c| width_char(&c, tab_width)).sum()
                    };
                    result.push_str(&text);
                    continue;
                }
                // Do the rendering (including selection where applicable)
                for c in text.chars() {
                    let disp_loc = Loc::at(x_disp, at_line);
                    let char_loc = Loc::at(x_char, at_line);
                    // Work out selection
                    let is_selected = selected_row && doc.is_this_loc_selected_disp(disp_loc, selection);
                    // Render the correct colour
                    if is_selected {
                        if cache_bg != selection_bg {
                            result += &selection_bg.to_string();
                            cache_bg = selection_bg;
                        }
                        if cache_fg != selection_fg {
                            result += &selection_fg.to_string();
                            cache_fg = selection_fg;
                        }
                    } else {
                        if cache_bg != editor_bg {
                            result += &editor_bg.to_string();
                            cache_bg = editor_bg;
                        }
                        if cache_fg != colour {
                            result += &colour.to_string();
                            cache_fg = colour;
                        }
                    }
                    // Render multi-cursors
                    let multi_cursor_here = has_secondary_cursors && doc.has_cursor(char_loc).is_some();
                    if multi_cursor_here {
                        result += &format!("{underline}{}{}", Bg(Color::White), Fg(Color::Black));
                    }
                    // Render the character
                    result.push(c);
                    // Reset any multi-cursor display
                    if multi_cursor_here {
                        result += &format!("{no_underline}{cache_bg}{cache_fg}");
                    }
                    x_char += 1;
                    let c_width = width_char(&c, tab_width);
                    x_disp += c_width;
                    total_width += c_width;
                }
            }
            result += &format!("{editor_fg}{editor_bg}{cache_fg}");
            result += &" ".repeat(w.saturating_sub(total_width));
        } else if config!(self.config, greeting_message).enabled && self.greet && has_file {
            // Render the greeting message (if enabled)
            result += &self.render_greeting(y, w, h)?;
        } else {
            // Empty line, just pad out with spaces to prevent artefacts
            result += &" ".repeat(w);
        }
        // Add on help message if applicable
        if help_message_here {
            result += &self.render_help_message(y)?;
        }
        // Send out the result
        Ok(result)
    }

    /// Render help message
    pub fn render_help_message(&self, y: usize) -> Result<String> {
        let tab_width = config!(self.config, document).tab_width;
        let colors = Fg(config!(self.config, colors).highlight.to_color()?);
        let editor_fg = Fg(config!(self.config, colors).editor_fg.to_color()?);
        let at = y.saturating_sub(self.render_cache.help_message_span.start);
        let max_width = self.render_cache.help_message_width;
        let (hl, msg) = self
            .render_cache
            .help_message
            .get(at)
            .map_or((false, " ".repeat(max_width)), |(hl, content)| {
                (*hl, content.to_string())
            });
        let extra_padding = " ".repeat(max_width.saturating_sub(width(&msg, tab_width)));
        if hl {
            Ok(format!("{colors}{msg}{extra_padding}{editor_fg}"))
        } else {
            Ok(format!("{editor_fg}{msg}{extra_padding}"))
        }
    }

    /// Take a token and try to break it down into a colour and text
    fn breakdown_token(
        token: TokOpt,
        sh: &SH,
        editor_fg: Fg,
        colors: &mut HashMap<String, Fg>,
    ) -> (String, Fg, Option<Feedback>) {
        match token {
            // Highlighted text
            TokOpt::Some(text, kind) => {
                use std::collections::hash_map::Entry;
                match colors.entry(kind) {
                    Entry::Occupied(entry) => (text, *entry.get(), None),
                    Entry::Vacant(entry) => match sh.get_theme(entry.key()) {
                        Ok(color) => (text, *entry.insert(Fg(color)), None),
                        Err(error) => (text, editor_fg, Some(Feedback::Error(error.to_string()))),
                    }
                }
            }
            // Unhighlighted text
            TokOpt::None(text) => (text, editor_fg, None),
        }
    }

    /// Get list of tabs
    pub fn get_tab_parts(
        &mut self,
        ptr: &[usize],
        lua: &Lua,
        w: usize,
    ) -> (Vec<String>, usize, usize) {
        let mut headers: Vec<String> = vec![];
        let mut idx = 0;
        let mut length = 0;
        let mut offset = 0;
        let tab_line = config!(self.config, tab_line);
        let separator_width = usize::from(tab_line.separators);
        let tab_width = config!(self.config, document).tab_width;
        let (tabs, doc_idx) = self.files.get_atom(ptr).unwrap_or_default();
        for (c, file) in tabs.iter().enumerate() {
            let render = tab_line.render(lua, file, &mut self.feedback);
            length += width(&render, tab_width) + separator_width;
            headers.push(render);
            if c == doc_idx {
                idx = headers.len().saturating_sub(1);
            }
            while c == doc_idx && length > w && headers.len() > 1 {
                let removed = headers.remove(0);
                length -= width(&removed, tab_width) + separator_width;
                idx = headers.len().saturating_sub(1);
                offset += 1;
            }
        }
        (headers, idx, offset)
    }

    /// Render the tab line at the top of the document
    #[allow(clippy::similar_names)]
    pub fn render_tab_line(&mut self, ptr: &[usize], lua: &Lua, w: usize) -> Result<String> {
        let tab_inactive_bg = Bg(config!(self.config, colors).tab_inactive_bg.to_color()?);
        let tab_inactive_fg = Fg(config!(self.config, colors).tab_inactive_fg.to_color()?);
        let tab_active_bg = Bg(config!(self.config, colors).tab_active_bg.to_color()?);
        let tab_active_fg = Fg(config!(self.config, colors).tab_active_fg.to_color()?);
        let tab_width = config!(self.config, document).tab_width;
        let separator_enabled = config!(self.config, tab_line).separators;
        let mut current_width = 0;
        let (tabs, idx, _) = self.get_tab_parts(ptr, lua, w);
        let mut result = format!("{tab_inactive_fg}{tab_inactive_bg}");
        for (c, header) in tabs.iter().enumerate() {
            // Work out what to render and what not to render based on situation
            let pushes_over =
                (current_width + width(header, tab_width) + usize::from(separator_enabled))
                    .saturating_sub(w);
            if current_width + width(header, tab_width) > w {
                break;
            }
            let render_sep = separator_enabled && pushes_over == 0;
            // Calculate the string format
            if c == idx {
                result += &format!(
                    "{tab_active_bg}{tab_active_fg}{}{header}{}{tab_inactive_fg}{tab_inactive_bg}{}",
                    SetAttribute(Attribute::Bold),
                    SetAttribute(Attribute::Reset),
                    if render_sep { "│" } else { "" },
                );
            } else {
                result += &format!("{header}{}", if render_sep { "│" } else { "" });
            }
            current_width += width(header, tab_width) + usize::from(render_sep);
            // Don't bother continuing to render if we've gone over
            if pushes_over > 0 {
                break;
            }
        }
        // Pad out
        result += &" ".to_string().repeat(w.saturating_sub(current_width));
        Ok(result)
    }

    /// Render the status line at the bottom of the document
    #[allow(clippy::similar_names)]
    pub fn render_status_line(&mut self, ptr: &[usize], lua: &Lua, w: usize) -> Result<String> {
        let editor_bg = Bg(config!(self.config, colors).editor_bg.to_color()?);
        let editor_fg = Fg(config!(self.config, colors).editor_fg.to_color()?);
        let status_bg = Bg(config!(self.config, colors).status_bg.to_color()?);
        let status_fg = Fg(config!(self.config, colors).status_fg.to_color()?);
        let mut result = String::new();
        result += &format!("{status_bg}{status_fg}");
        match config!(self.config, status_line).render(ptr, self, lua, w) {
            Ok(content) => {
                if content.is_empty() {
                    result += &" ".repeat(w);
                } else {
                    result += &format!(
                        "{}{content}{}",
                        SetAttribute(Attribute::Bold),
                        SetAttribute(Attribute::Reset),
                    );
                }
            }
            Err(lua_error) => {
                result += &" ".repeat(w);
                handle_lua_error("status_line", Err(lua_error), &mut self.feedback);
            }
        }
        result += &format!("{editor_fg}{editor_bg}");
        Ok(result)
    }

    /// Render the feedback line
    pub fn render_feedback_line(&mut self, w: usize, h: usize) -> Result<()> {
        self.terminal.goto(0, h + 2);
        let content = self.feedback.render(&config!(self.config, colors), w)?;
        display!(self, content);
        Ok(())
    }

    /// Render the greeting message
    fn render_greeting(&mut self, y: usize, w: usize, h: usize) -> Result<String> {
        // Produce the greeting message
        let colors = config!(self.config, colors);
        let highlight = Fg(colors.highlight.to_color()?).to_string();
        let editor_fg = Fg(colors.editor_fg.to_color()?).to_string();
        let (message, highlights) = &self.render_cache.greeting_message;
        let message: Vec<&str> = message.split('\n').collect();
        // Select the correct line
        let greeting_span = (h / 4)..(h / 4 + message.len());
        let line = if greeting_span.contains(&y) {
            message[y.saturating_sub(h / 4)]
        } else {
            ""
        };
        let mut content = alinio::align::center(line, w).unwrap_or_default();
        if highlights.contains(&y.saturating_sub(h / 4)) {
            content = format!("{highlight}{content}{editor_fg}");
        }
        // Output
        Ok(content)
    }

    /// Render a line in the file tree
    #[allow(clippy::similar_names)]
    fn render_file_tree(&mut self, y: usize, length: usize) -> Result<String> {
        let y = y + self.render_cache.file_tree_offset;
        let selected = self.render_cache.file_tree_selection == Some(y);
        let ft_bg = Bg(config!(self.config, colors).file_tree_bg.to_color()?);
        let ft_fg = Fg(config!(self.config, colors).file_tree_fg.to_color()?);
        let ft_selection_bg = Bg(config!(self.config, colors)
            .file_tree_selection_bg
            .to_color()?);
        let ft_selection_fg = Fg(config!(self.config, colors)
            .file_tree_selection_fg
            .to_color()?);
        let ft_colors = config!(self.config, colors);
        // Perform the rendering
        let mut total_length = 0;
        let line = self.render_cache.file_tree.get(y);
        let mut line = if let Some((padding, icon, icon_colour, name)) = line {
            total_length = padding * 2 + width(icon, 4) + width(name, 4);
            if let (Some(colour), false) = (icon_colour, selected) {
                let colour = Fg(match colour.as_str() {
                    "red" => ft_colors.file_tree_red.to_color()?,
                    "orange" => ft_colors.file_tree_orange.to_color()?,
                    "yellow" => ft_colors.file_tree_yellow.to_color()?,
                    "green" => ft_colors.file_tree_green.to_color()?,
                    "lightblue" => ft_colors.file_tree_lightblue.to_color()?,
                    "darkblue" => ft_colors.file_tree_darkblue.to_color()?,
                    "purple" => ft_colors.file_tree_purple.to_color()?,
                    "pink" => ft_colors.file_tree_pink.to_color()?,
                    "brown" => ft_colors.file_tree_brown.to_color()?,
                    "grey" => ft_colors.file_tree_grey.to_color()?,
                    _ => Color::White,
                });
                format!("{}{colour}{icon}{ft_fg}{name}", "  ".repeat(*padding))
            } else {
                format!("{}{icon}{name}", "  ".repeat(*padding))
            }
        } else {
            String::new()
        };
        while total_length > length {
            if let Some(ch) = line.pop() {
                total_length -= width_char(&ch, 4);
            } else {
                break;
            }
        }
        line += &" ".repeat(length.saturating_sub(total_length));
        // Return result
        if selected {
            Ok(format!("{ft_selection_bg}{ft_selection_fg}{line}"))
        } else {
            Ok(format!("{ft_bg}{ft_fg}{line}"))
        }
    }

    /// Render the line of a terminal
    #[allow(clippy::similar_names)]
    #[cfg(not(target_os = "windows"))]
    fn render_terminal(&mut self, fc: &Vec<usize>, y: usize, l: usize, h: usize) -> Result<String> {
        let viewport = self
            .render_cache
            .terminal_viewports
            .entry(fc.clone())
            .or_insert_with(|| {
                let Some(FileLayout::Terminal(term)) = self.files.get_raw(fc) else {
                    unreachable!("terminal pane must refer to a terminal");
                };
                let term = term.lock().unwrap();
                // Snapshot only the visible tail, once per pane and frame.
                let mut lines: Vec<_> = term.output
                    .rsplit('\n')
                    .take(h.max(1))
                    .map(str::to_owned)
                    .collect();
                lines.reverse();
                TerminalViewport { lines, input: term.input.clone() }
            });
        let editor_fg = Fg(config!(self.config, colors).editor_fg.to_color()?).to_string();
        let editor_bg = Bg(config!(self.config, colors).editor_bg.to_color()?).to_string();
        let reset = SetAttribute(Attribute::NoBold);
        let (line, pad) = if let Some(line) = viewport.lines.get(y) {
            let line = line.replace('\r', "");
            // Replace resets with editor style and exclude escape sequences from the width.
            let mut visible_line = replace_reset(&strip_escape_codes(&line), &editor_bg, &editor_fg);
            let mut w = width(&remove_ansi_codes(&line), 4);
            // Put the input and cursor on the final row of the focused terminal.
            if viewport.lines.len() - 1 == y && self.ptr == *fc {
                visible_line += &format!("{editor_fg}{reset}{}", viewport.input);
                w += width(&viewport.input, 4);
                self.render_cache.term_cursor = Some(Loc { x: w, y });
            }
            (visible_line, l.saturating_sub(w))
        } else {
            (" ".repeat(l), 0)
        };
        Ok(format!(
            "{reset}{editor_fg}{editor_bg}{line}{}",
            " ".repeat(pad)
        ))
    }

    /// Just render a blank space in place of terminal if on windows
    #[cfg(target_os = "windows")]
    fn render_terminal(&mut self, _: &Vec<usize>, _: usize, l: usize, _: usize) -> Result<String> {
        Ok(" ".repeat(l))
    }

    /// Display a prompt in the document
    pub fn prompt<S: Into<String>>(&mut self, prompt: S) -> Result<String> {
        let prompt = prompt.into();
        let mut input = String::new();
        let mut done = false;
        // Enter into a menu that asks for a prompt
        while !done {
            let h = size()?.h;
            let w = size()?.w;
            // Render prompt message
            self.terminal.prepare_line(h);
            self.terminal.show_cursor();
            let editor_bg = Bg(config!(self.config, colors).editor_bg.to_color()?);
            display!(
                self,
                editor_bg,
                prompt.clone(),
                ": ",
                input.clone(),
                " ".to_string().repeat(w)
            );
            let tab_width = config!(self.config, document).tab_width;
            self.terminal.goto(width(&prompt, tab_width) + width(&input, tab_width) + 2, h);
            self.terminal.flush()?;
            // Handle events
            if let Some((modifiers, code)) =
                key_event(&wait_for_event_hog(self), &mut self.macro_man)
            {
                match (modifiers, code) {
                    // Exit the menu when the enter key is pressed
                    (KMod::NONE, KCode::Enter) => done = true,
                    // Cancel operation
                    (KMod::NONE, KCode::Esc) => return Err(OxError::Cancelled),
                    // Remove from the input string if the user presses backspace
                    (KMod::NONE, KCode::Backspace) => {
                        input.pop();
                    }
                    // Add to the input string if the user presses a character
                    (KMod::NONE | KMod::SHIFT, KCode::Char(c)) => input.push(c),
                    _ => (),
                }
            }
        }
        // Return input string result
        Ok(input)
    }

    /// Prompt for selecting a file
    #[allow(clippy::similar_names)]
    pub fn path_prompt(&mut self) -> Result<String> {
        let mut input = get_cwd()
            .map(|p| {
                if p.ends_with(std::path::MAIN_SEPARATOR) {
                    p
                } else {
                    p + std::path::MAIN_SEPARATOR_STR
                }
            })
            .unwrap_or_default();
        let mut offset = 0;
        let mut done = false;
        let mut old_suggestions = vec![];
        // Enter into a menu that asks for a prompt
        while !done {
            // Find the suggested files and folders
            let parent = if input.ends_with('/') || input.ends_with('\\') {
                input.to_string()
            } else {
                get_parent(&input).unwrap_or_default()
            };
            let suggestions = list_dir(&parent)
                .unwrap_or_default()
                .iter()
                .filter(|p| p.starts_with(&input))
                .cloned()
                .collect::<Vec<_>>();
            // Reset offset if we've changed suggestions / out of bounds
            if suggestions != old_suggestions || offset >= suggestions.len() {
                offset = 0;
            }
            old_suggestions.clone_from(&suggestions);
            // Select suggestion
            let mut suggestion = suggestions
                .get(offset)
                .map(std::string::ToString::to_string)
                .unwrap_or(input.clone());
            // Render prompt message
            let h = size()?.h;
            self.terminal.prepare_line(h);
            self.terminal.show_cursor();
            let suggestion_text = suggestion
                .chars()
                .skip(input.chars().count())
                .collect::<String>();
            let editor_fg = Fg(config!(self.config, colors).editor_fg.to_color()?);
            let editor_bg = Bg(config!(self.config, colors).editor_bg.to_color()?);
            let tab_width = config!(self.config, document).tab_width;
            let total_width = width(&input, tab_width) + width(&suggestion_text, tab_width);
            let padding = " ".repeat(size()?.w.saturating_sub(total_width));
            display!(
                self,
                editor_bg,
                "Path: ",
                input.clone(),
                Fg(Color::DarkGrey),
                suggestion_text,
                padding,
                editor_fg
            );
            let tab_width = config!(self.config, document).tab_width;
            self.terminal.goto(6 + width(&input, tab_width), h);
            self.terminal.flush()?;
            // Handle events
            if let Some((modifiers, code)) =
                key_event(&wait_for_event_hog(self), &mut self.macro_man)
            {
                match (modifiers, code) {
                    // Exit the menu when the enter key is pressed
                    (KMod::NONE, KCode::Enter) => done = true,
                    // Cancel when escape key is pressed
                    (KMod::NONE, KCode::Esc) => return Err(OxError::Cancelled),
                    // Remove from the input string if the user presses backspace
                    (KMod::NONE, KCode::Backspace) => {
                        input.pop();
                    }
                    // Add to the input string if the user presses a character
                    (KMod::NONE | KMod::SHIFT, KCode::Char(c)) => input.push(c),
                    // Autocomplete path
                    (KMod::NONE, KCode::Right) => {
                        if file_or_dir(&suggestion) == "directory" {
                            suggestion.push(std::path::MAIN_SEPARATOR);
                        }
                        input = suggestion;
                        offset = 0;
                    }
                    // Go up a directory
                    (KMod::NONE, KCode::Left) => {
                        if let Some(parent) = Path::new(&input).parent().and_then(Path::to_str) {
                            if !parent.is_empty() {
                                input = parent.to_string();
                                if !input.ends_with(std::path::is_separator) {
                                    input.push(std::path::MAIN_SEPARATOR);
                                }
                                offset = 0;
                            }
                        }
                    }
                    // Cycle through suggestions
                    (KMod::SHIFT, KCode::BackTab) => offset = offset.saturating_sub(1),
                    (KMod::NONE, KCode::Tab) => {
                        if offset + 1 < suggestions.len() {
                            offset += 1;
                        }
                    }
                    _ => (),
                }
            }
        }
        // Return input string result
        Ok(input)
    }

    /// Confirmation dialog
    pub fn confirm(&mut self, msg: &str) -> Result<bool> {
        let mut done = false;
        let mut result = false;
        // Enter into the confirmation menu
        self.terminal.hide_cursor();
        while !done {
            let h = size()?.h;
            let w = size()?.w;
            // Render message
            self.feedback = Feedback::Warning(msg.to_string());
            self.render_feedback_line(w, h)?;
            self.terminal.flush()?;
            // Handle events
            if let Some((modifiers, code)) =
                key_event(&wait_for_event_hog(self), &mut self.macro_man)
            {
                match (modifiers, code) {
                    // Exit the menu when the enter key is pressed
                    (KMod::NONE, KCode::Esc) => {
                        done = true;
                        self.feedback = Feedback::None;
                    }
                    // Add to the input string if the user presses a character
                    (KMod::CONTROL, KCode::Char('q')) => {
                        done = true;
                        result = true;
                        self.feedback = Feedback::None;
                    }
                    _ => (),
                }
            }
        }
        self.terminal.show_cursor();
        Ok(result)
    }

    /// Append any missed lines to the syntax highlighter
    pub fn update_highlighter(&mut self) {
        if self.active {
            if let Some(file) = self.files.get_mut(&self.ptr) {
                Self::append_highlight(file);
            }
        }
    }

    /// Keep multiline syntax state in order as the prepared prefix grows.
    fn append_highlight(file: &mut FileContainer) {
        let highlighted = file.highlighter.line_ref.len();
        let prepared = file.doc.info.loaded_to;
        if highlighted < prepared {
            for line in &file.doc.lines[highlighted..prepared] {
                file.highlighter.append(line);
            }
        }
    }

    /// Gets a mutable reference to the current document's highlighter.
    pub fn highlighter(&mut self) -> &mut Highlighter {
        &mut self.files.get_mut(&self.ptr).unwrap().highlighter
    }

    /// Reload the whole document in the highlighter
    pub fn reload_highlight(&mut self) {
        if let Some(file) = self.files.get_mut(&self.ptr) {
            file.highlighter.run(&file.doc.lines);
        }
    }

    /// Work out how much to push the document to the right (to make way for line numbers)
    pub fn dent(&self) -> usize {
        self.try_doc().map_or(0, |doc| config!(self.config, line_numbers).gutter(doc.len_lines()))
    }
}
