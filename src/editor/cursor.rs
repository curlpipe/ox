/// Functions for moving the cursor around
use crate::{config, ged, handle_event, CEvent, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use kaolinite::event::Status;
use mlua::{AnyUserData, Lua};

use super::Editor;

impl Editor {
    pub fn merge_cursors(&mut self) {
        if let Some(doc) = self.try_doc_mut() {
            let mut seen = std::collections::BTreeSet::from([doc.char_loc()]);
            doc.secondary_cursors.retain(|loc| seen.insert(*loc));
        }
    }

    /// Move the cursor up
    pub fn select_up(&mut self) {
        if let Some(doc) = self.try_doc_mut() {
            doc.select_up();
        }
    }

    /// Move the cursor down
    pub fn select_down(&mut self) {
        if let Some(doc) = self.try_doc_mut() {
            doc.select_down();
        }
    }

    /// Move the cursor left
    pub fn select_left(&mut self) {
        let wrapping = config!(self.config, document).wrap_cursor;
        if let Some(doc) = self.try_doc_mut() {
            let status = doc.select_left();
            // Cursor wrapping if cursor hits the start of the line
            if status == Status::StartOfLine && doc.loc().y != 0 && wrapping {
                doc.select_up();
                doc.select_end();
            }
        }
    }

    /// Move the cursor right
    pub fn select_right(&mut self) {
        let wrapping = config!(self.config, document).wrap_cursor;
        if let Some(doc) = self.try_doc_mut() {
            let status = doc.select_right();
            // Cursor wrapping if cursor hits the end of a line
            if status == Status::EndOfLine && wrapping {
                doc.select_down();
                doc.select_home();
            }
        }
    }

    /// Select the whole document
    pub fn select_all(&mut self) {
        if let Some(doc) = self.try_doc_mut() {
            doc.move_top();
            doc.select_bottom();
        }
    }

    /// Move the cursor up
    pub fn up(&mut self) {
        if let Some(doc) = self.try_doc_mut() {
            doc.move_up();
        }
    }

    /// Move the cursor down
    pub fn down(&mut self) {
        if let Some(doc) = self.try_doc_mut() {
            doc.move_down();
        }
    }

    /// Move the cursor left
    pub fn left(&mut self) {
        let wrapping = config!(self.config, document).wrap_cursor;
        if let Some(doc) = self.try_doc_mut() {
            let status = doc.move_left();
            // Cursor wrapping if cursor hits the start of the line
            if status == Status::StartOfLine && doc.loc().y != 0 && wrapping {
                doc.move_up();
                doc.move_end();
            }
        }
    }

    /// Move the cursor right
    pub fn right(&mut self) {
        let wrapping = config!(self.config, document).wrap_cursor;
        if let Some(doc) = self.try_doc_mut() {
            let status = doc.move_right();
            // Cursor wrapping if cursor hits the end of a line
            if status == Status::EndOfLine && wrapping {
                doc.move_down();
                doc.move_home();
            }
        }
    }

    /// Move the cursor to the previous word in the line
    pub fn prev_word(&mut self) {
        let wrapping = config!(self.config, document).wrap_cursor;
        if let Some(doc) = self.try_doc_mut() {
            let status = doc.move_prev_word();
            if status == Status::StartOfLine && wrapping {
                doc.move_up();
                doc.move_end();
            }
        }
    }

    /// Move the cursor to the next word in the line
    pub fn next_word(&mut self) {
        let wrapping = config!(self.config, document).wrap_cursor;
        if let Some(doc) = self.try_doc_mut() {
            let status = doc.move_next_word();
            if status == Status::EndOfLine && wrapping {
                doc.move_down();
                doc.move_home();
            }
        }
    }
}

/// Handle multiple cursors (replay a key event for each of them)
pub fn handle_multiple_cursors(editor: &AnyUserData, event: &CEvent, lua: &Lua) -> Result<()> {
    let vertical = matches!(event, CEvent::Key(KeyEvent {
        code: KeyCode::Up | KeyCode::Down, modifiers: KeyModifiers::NONE, ..
    }));
    let columns = std::mem::take(&mut ged!(mut &editor).cursor_columns);
    let count = ged!(&editor)
        .try_doc()
        .map_or(0, |doc| doc.secondary_cursors.len());
    for index in 0..count {
        let primary_column = {
            let mut editor = ged!(mut &editor);
            let Some(doc) = editor.try_doc_mut() else {
                break;
            };
            let Some(&secondary) = doc.secondary_cursors.get(index) else {
                break;
            };
            let primary = doc.char_loc();
            let column = doc.old_cursor;
            // Track the primary cursor through the edit in the secondary cursor's slot.
            doc.secondary_cursors[index] = primary;
            doc.move_to(&secondary);
            if vertical && let Some(&preferred) = columns.get(&secondary) {
                doc.old_cursor = preferred;
            }
            column
        };

        let result = handle_event(editor, event, lua);

        let mut editor = ged!(mut &editor);
        if let Some(doc) = editor.try_doc_mut() {
            let secondary = doc.char_loc();
            let column = doc.old_cursor;
            if let Some(primary) = doc.secondary_cursors.get_mut(index) {
                let primary = std::mem::replace(primary, secondary);
                doc.move_to(&primary);
                if vertical {
                    doc.old_cursor = primary_column;
                    editor.cursor_columns.insert(secondary, column);
                }
            }
        }
        result?;
    }
    // A pending caret may still need to move or delete at the primary's new position.
    ged!(mut &editor).merge_cursors();
    Ok(())
}
// Determine whether an event should be acted on by the multi cursor
#[allow(clippy::module_name_repetitions)]
pub fn allowed_by_multi_cursor(event: &CEvent) -> bool {
    matches!(
        event,
        CEvent::Key(
            KeyEvent {
                code: KeyCode::Tab
                    | KeyCode::Backspace
                    | KeyCode::Delete
                    | KeyCode::Enter
                    | KeyCode::Home
                    | KeyCode::End
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Left
                    | KeyCode::Right,
                modifiers: KeyModifiers::NONE,
                ..
            } | KeyEvent {
                code: KeyCode::Char(_),
                modifiers: KeyModifiers::NONE | KeyModifiers::SHIFT,
                ..
            } | KeyEvent {
                code: KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Char('w' | '\u{17}'),
                modifiers: KeyModifiers::CONTROL,
                ..
            }
        )
    )
}
