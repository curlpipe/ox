use crate::editor::{DocumentMouse, FileLayout};
use crate::events::EditorInput;
/// For handling mouse events
use crate::{config, Result};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use kaolinite::{utils::width, Loc};
use mlua::Lua;
use std::time::{Duration, Instant};

use super::Editor;

/// Represents where the mouse has clicked / been dragged
enum MouseLocation {
    /// Where the mouse has clicked within a file
    File(Vec<usize>, Loc),
    /// Where the mouse has clicked on a tab
    Tabs(Vec<usize>, usize),
    /// Where the mouse has clicked in the terminal
    Terminal(Vec<usize>),
    /// Mouse has clicked nothing of importance
    Out,
}

impl Editor {
    pub fn handle_mouse_event(&mut self, lua: &Lua, event: MouseEvent) -> Result<()> {
        // Record the selection that the gesture produced in the active document if macro man is recording.
        let record = self.macro_man.recording
            && matches!(
                event.kind,
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
                    | MouseEventKind::Drag(MouseButton::Left | MouseButton::Right)
            )
            && matches!(self.find_mouse_location(lua, event), MouseLocation::File(ptr, _) if ptr == self.ptr);
        
        // Apply the mouse event
        self.apply_mouse_event(lua, event)?;

        // Actually record the final position the mouse ended up if we're recording a macro
        if record {
            if let Some(doc) = self.try_doc() {
                let mouse = DocumentMouse::capture(doc);
                self.macro_man.sequence.push(EditorInput::DocumentMouse(mouse));
            }
        }
        Ok(())
    }

    /// Finds the position of the mouse within the viewport
    fn find_mouse_location(&mut self, lua: &Lua, event: MouseEvent) -> MouseLocation {
        // Calculate various things beforehand
        let row = event.row as usize;
        let col = event.column as usize;
        let tab = self.push_down;
        // From a mouse click, locate the split that the user has clicked on
        let at_idx = self
            .render_cache
            .span
            .iter()
            .find(|(_, area)| area.contains(col as i64, row as i64));
        if let Some((idx, area)) = at_idx {
            let area = *area;
            let idx = idx.clone();
            // Calculate the current dent in this split
            match self.files.get_raw(&idx) {
                Some(FileLayout::Atom(tabs, doc_idx)) => {
                    let Some(file) = tabs.get(*doc_idx) else { return MouseLocation::Out };
                    let dent = config!(self.config, line_numbers).gutter_in(file.doc.len_lines(), area.w as usize);
                    // Split that user clicked in located - adjust event location
                    let clicked = Loc {
                        x: col - area.left(),
                        y: row - area.y as usize,
                    };
                    // Work out where the user clicked
                    if clicked.y == 0 && tab != 0 {
                        // Clicked on tab line
                        let (tabs, _, offset) =
                            self.get_tab_parts(&idx, lua, area.w as usize);
                        // Try to work out which tab we clicked on
                        let separator_width = usize::from(config!(self.config, tab_line).separators);
                        let tab_width = config!(self.config, document).tab_width;
                        let mut c = clicked.x;
                        for (i, header) in tabs.iter().enumerate() {
                            let header_len = width(header, tab_width) + separator_width;
                            if c < header_len {
                                // This tab was clicked on
                                return MouseLocation::Tabs(idx.clone(), i + offset);
                            }
                            c -= header_len;
                        }
                        // Did not click on a tab
                        MouseLocation::Out
                    } else if clicked.y + 1 == area.h as usize && area.h > 1 {
                        MouseLocation::Out
                    } else if clicked.x < dent && !matches!(event.kind,
                        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
                        | MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight
                        | MouseEventKind::Drag(MouseButton::Left)
                    ) {
                        MouseLocation::Out
                    } else {
                        let offset = file.doc.offset;
                        MouseLocation::File(idx, Loc {
                            x: if clicked.x < dent { 0 } else { clicked.x - dent + offset.x },
                            y: clicked.y.saturating_sub(tab) + offset.y,
                        })
                    }
                }
                Some(FileLayout::Terminal(_)) => MouseLocation::Terminal(idx),
                _ => MouseLocation::Out,
            }
        } else {
            MouseLocation::Out
        }
    }

    /// Handles a mouse event (dragging / clicking)
    #[allow(clippy::too_many_lines)]
    fn apply_mouse_event(&mut self, lua: &Lua, event: MouseEvent) -> Result<()> {
        if !event.modifiers.is_empty() || !matches!(event.kind,
            MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
        ) {
            self.last_click = None;
        }
        match event.modifiers {
            KeyModifiers::NONE => match event.kind {
                // Single click
                MouseEventKind::Down(MouseButton::Left) => {
                    let location = self.find_mouse_location(lua, event);
                    // Determine if there has been a click within 500ms
                    if let Some((time, last_event)) = self.last_click.take() {
                        let now = Instant::now();
                        let short_period = now.duration_since(time) <= Duration::from_millis(500);
                        let same_location =
                            last_event.column == event.column && last_event.row == event.row;
                        // If the user quickly clicked twice in the same location
                        if short_period && same_location {
                            self.handle_double_click(lua, event);
                            return Ok(());
                        }
                    }
                    match location {
                        MouseLocation::File(idx, mut loc) => {
                            self.last_click = Some((Instant::now(), event));
                            self.ptr.clone_from(&idx);
                            self.update_cwd();
                            if let Some(doc) = self.try_doc_mut() {
                                doc.clear_cursors();
                                loc.x = doc.character_idx(&loc);
                                doc.move_to(&loc);
                                doc.old_cursor = doc.loc().x;
                            }
                        }
                        MouseLocation::Tabs(idx, i) => {
                            self.files.move_to(idx.clone(), i);
                            self.ptr.clone_from(&idx);
                            self.update_cwd();
                        }
                        MouseLocation::Terminal(idx) => {
                            // Move focus to the index
                            self.ptr.clone_from(&idx);
                        }
                        MouseLocation::Out => (),
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    // Select the current line
                    if let MouseLocation::File(idx, loc) = self.find_mouse_location(lua, event) {
                        self.ptr.clone_from(&idx);
                        self.update_cwd();
                        if let Some(doc) = self.try_doc_mut() {
                            doc.clear_cursors();
                            doc.select_line_at(loc.y);
                            let line = doc.line(loc.y).unwrap_or_default();
                            self.alt_click_state = Some((
                                Loc {
                                    x: 0,
                                    y: doc.loc().y,
                                },
                                Loc {
                                    x: line.chars().count(),
                                    y: doc.loc().y,
                                },
                            ));
                        }
                    }
                }
                MouseEventKind::Up(MouseButton::Right) => {
                    self.alt_click_state = None;
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.alt_click_state = None;
                }
                // Mouse drag
                MouseEventKind::Drag(MouseButton::Left) => {
                    match self.find_mouse_location(lua, event) {
                        MouseLocation::File(idx, mut loc) => {
                            let word = self.alt_click_state;
                            if self.ptr == idx && let Some(doc) = self.try_doc_mut() {
                                if let Some((dbl_start, dbl_end)) = word {
                                    let (start, end) = doc.word_at(&loc);
                                    if start < dbl_start {
                                        doc.move_to(&dbl_end);
                                        doc.select_to(&start);
                                    } else {
                                        doc.move_to(&dbl_start);
                                        doc.select_to(&end.max(dbl_end));
                                    }
                                } else {
                                    loc.x = doc.character_idx(&loc);
                                    doc.select_to(&loc);
                                }
                            }
                        }
                        MouseLocation::Tabs(_, _)
                        | MouseLocation::Out
                        | MouseLocation::Terminal(_) => (),
                    }
                }
                MouseEventKind::Drag(MouseButton::Right) => {
                    match self.find_mouse_location(lua, event) {
                        MouseLocation::File(idx, mut loc) => {
                            if self.ptr == idx && self.try_doc().is_some() {
                                let doc = self.try_doc_mut().unwrap();
                                loc.x = doc.character_idx(&loc);
                                if let Some((line_start, line_end)) = self.alt_click_state {
                                    let doc = self.try_doc().unwrap();
                                    if loc.y > doc.cursor.selection_end.y {
                                        let line = doc.line(loc.y).unwrap_or_default();
                                        let doc = self.try_doc_mut().unwrap();
                                        doc.move_to(&line_start);
                                        doc.select_to(&Loc {
                                            x: line.chars().count(),
                                            y: loc.y,
                                        });
                                    } else {
                                        let doc = self.try_doc_mut().unwrap();
                                        doc.move_to(&line_end);
                                        doc.select_to(&Loc { x: 0, y: loc.y });
                                    }
                                } else {
                                    self.try_doc_mut().unwrap().select_to(&loc);
                                }
                            }
                        }
                        MouseLocation::Tabs(_, _)
                        | MouseLocation::Out
                        | MouseLocation::Terminal(_) => (),
                    }
                }
                // Mouse scroll behaviour
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                    let scroll_amount = config!(self.config, terminal).scroll_amount;
                    if let MouseLocation::File(idx, _) = self.find_mouse_location(lua, event) {
                        if let Some(doc) = self.files.get_mut(&idx).map(|file| &mut file.doc) {
                            for _ in 0..scroll_amount {
                                if event.kind == MouseEventKind::ScrollDown {
                                    doc.scroll_down();
                                } else {
                                    doc.scroll_up();
                                }
                            }
                        }
                    }
                }
                MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight => {
                    let amount = config!(self.config, terminal).scroll_amount;
                    if let MouseLocation::File(idx, _) = self.find_mouse_location(lua, event)
                        && let Some(file) = self.files.get_mut(&idx)
                    {
                        let doc = &mut file.doc;
                        if event.kind == MouseEventKind::ScrollLeft {
                            doc.offset.x = doc.offset.x.saturating_sub(amount);
                        } else {
                            let longest = doc.lines.iter().skip(doc.offset.y).take(doc.size.h)
                                .map(|line| width(line, doc.tab_width)).max().unwrap_or(0);
                            doc.offset.x = (doc.offset.x + amount).min(longest.saturating_sub(doc.size.w));
                        }
                    }
                }
                _ => (),
            },
            KeyModifiers::SHIFT if event.kind == MouseEventKind::Down(MouseButton::Left) => {
                if let MouseLocation::File(idx, mut loc) = self.find_mouse_location(lua, event)
                    && idx == self.ptr && let Some(doc) = self.try_doc_mut()
                {
                    loc.x = doc.character_idx(&loc);
                    doc.select_to(&loc);
                    doc.old_cursor = doc.loc().x;
                }
            }
            // Multi cursor behaviour
            KeyModifiers::CONTROL => {
                if let MouseEventKind::Down(MouseButton::Left) = event.kind {
                    if let MouseLocation::File(idx, mut loc) = self.find_mouse_location(lua, event) {
                        self.ptr.clone_from(&idx);
                        self.update_cwd();
                        if let Some(doc) = self.try_doc_mut() {
                            loc.x = doc.character_idx(&loc);
                            if loc != doc.char_loc() {
                                doc.cancel_selection();
                                doc.new_cursor(loc);
                            }
                            doc.commit();
                        }
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }

    /// Handle a double-click event
    pub fn handle_double_click(&mut self, lua: &Lua, event: MouseEvent) {
        // Select the current word
        if let MouseLocation::File(idx, loc) = self.find_mouse_location(lua, event) {
            self.ptr.clone_from(&idx);
            self.update_cwd();
            if let Some(doc) = self.try_doc_mut() {
                if doc.lines.get(loc.y).is_none_or(|line| loc.x >= width(line, doc.tab_width)) {
                    return;
                }
                doc.select_word_at(&loc);
                let selection = doc.selection_anchor();
                let cursor = doc.char_loc();
                self.alt_click_state = Some((selection, cursor));
            }
        }
    }
}
