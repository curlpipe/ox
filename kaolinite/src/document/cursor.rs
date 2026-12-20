use crate::event::Status;
use crate::utils::soft_tab_at;
use crate::{Document, Loc};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Defines a cursor's position and any selection it may be covering
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cursor {
    pub loc: Loc,
    pub selection_end: Loc,
    pub selection_char: usize,
}

impl Document {
    /// Move the cursor up
    pub fn move_up(&mut self) -> Status {
        let r = self.select_up();
        self.cancel_selection();
        r
    }

    /// Select with the cursor up
    pub fn select_up(&mut self) -> Status {
        // Return if already at start of document
        if self.loc().y == 0 {
            return Status::StartOfFile;
        }
        self.cursor.loc.y = self.cursor.loc.y.saturating_sub(1);
        self.cursor.loc.x = self.old_cursor;
        // Snap to end of line
        self.fix_dangling_cursor();
        // Move back if in the middle of a longer character
        self.fix_split();
        // Update the character pointer
        self.update_char_ptr();
        self.bring_cursor_in_viewport();
        Status::None
    }

    /// Move the cursor down
    pub fn move_down(&mut self) -> Status {
        let r = self.select_down();
        self.cancel_selection();
        r
    }

    /// Select with the cursor down
    pub fn select_down(&mut self) -> Status {
        // Return if already on end of document
        if self.len_lines() < self.loc().y + 1 {
            return Status::EndOfFile;
        }
        self.cursor.loc.y += 1;
        self.cursor.loc.x = self.old_cursor;
        // Snap to end of line
        self.fix_dangling_cursor();
        // Move back if in the middle of a longer character
        self.fix_split();
        // Update the character pointer
        self.update_char_ptr();
        self.bring_cursor_in_viewport();
        Status::None
    }

    /// Character range of the grapheme containing x on the current line.
    #[must_use]
    pub fn grapheme_range(&self, x: usize) -> Range<usize> {
        let Some(line) = self.lines.get(self.loc().y) else { return x..x };
        if x >= line.len() {
            return x..x;
        }
        if line.is_ascii() {
            return x..x + 1;
        }
        let mut start = 0;
        for cluster in line.graphemes(true) {
            let end = start + cluster.chars().count();
            if x < end {
                return start..end;
            }
            start = end;
        }
        x..x
    }

    /// Move the cursor left
    pub fn move_left(&mut self) -> Status {
        let r = self.select_left();
        self.cancel_selection();
        r
    }

    /// Select with the cursor left
    pub fn select_left(&mut self) -> Status {
        // Return if already at start of line
        if self.char_ptr == 0 {
            return Status::StartOfLine;
        }
        let Some(line) = self.lines.get(self.loc().y) else { return Status::StartOfLine };
        self.char_ptr = self.char_ptr.checked_sub(self.tab_width)
            .filter(|&start| soft_tab_at(line, start, self.tab_width))
            .unwrap_or_else(|| self.grapheme_range(self.char_ptr - 1).start);
        self.cursor.loc.x = self.display_idx(&self.char_loc());
        self.bring_cursor_in_viewport();
        self.old_cursor = self.loc().x;
        Status::None
    }

    /// Move the cursor right
    pub fn move_right(&mut self) -> Status {
        let r = self.select_right();
        self.cancel_selection();
        r
    }

    /// Select with the cursor right
    pub fn select_right(&mut self) -> Status {
        // Return if already on end of line
        let line = self.lines.get(self.loc().y)
            .map(String::as_str)
            .unwrap_or_default();
        let length = line.chars().count();
        if self.char_ptr >= length {
            return Status::EndOfLine;
        }
        self.char_ptr = if soft_tab_at(line, self.char_ptr, self.tab_width) {
            self.char_ptr + self.tab_width
        } else {
            self.grapheme_range(self.char_ptr).end
        };
        self.cursor.loc.x = self.display_idx(&self.char_loc());
        self.bring_cursor_in_viewport();
        self.old_cursor = self.loc().x;
        Status::None
    }

    /// Move to the start of the line
    pub fn move_home(&mut self) {
        self.select_home();
        self.cancel_selection();
    }

    /// Select to the start of the line
    pub fn select_home(&mut self) {
        self.cursor.loc.x = 0;
        self.char_ptr = 0;
        self.old_cursor = 0;
        self.bring_cursor_in_viewport();
    }

    /// Move to the end of the line
    pub fn move_end(&mut self) {
        self.select_end();
        self.cancel_selection();
    }

    /// Select to the end of the line
    pub fn select_end(&mut self) {
        let line = self.line(self.loc().y).unwrap_or_default();
        let length = line.chars().count();
        self.select_to_x(length);
        self.old_cursor = self.loc().x;
    }

    /// Move to the top of the document
    pub fn move_top(&mut self) {
        self.move_to(&Loc::at(0, 0));
    }

    /// Move to the bottom of the document
    pub fn move_bottom(&mut self) {
        let last = self.len_lines();
        self.move_to(&Loc::at(0, last));
        self.old_cursor = 0;
    }

    /// Select to the top of the document
    pub fn select_top(&mut self) {
        self.select_to(&Loc::at(0, 0));
        self.old_cursor = self.loc().x;
    }

    /// Select to the bottom of the document
    pub fn select_bottom(&mut self) {
        let last = self.len_lines();
        self.select_to(&Loc::at(0, last));
        self.old_cursor = self.loc().x;
    }

    /// Move up by 1 page
    pub fn move_page_up(&mut self) {
        self.clear_cursors();
        // Set x to 0
        self.cursor.loc.x = 0;
        self.char_ptr = 0;
        self.old_cursor = 0;
        // Calculate where to move the cursor
        let new_cursor_y = self.cursor.loc.y.saturating_sub(self.size.h);
        // Move to the new location and shift down offset proportionally
        self.cursor.loc.y = new_cursor_y;
        self.offset.y = self.offset.y.saturating_sub(self.size.h);
        // Clean up
        self.cancel_selection();
    }

    /// Move down by 1 page
    pub fn move_page_down(&mut self) {
        self.clear_cursors();
        // Set x to 0
        self.cursor.loc.x = 0;
        self.char_ptr = 0;
        self.old_cursor = 0;
        // Calculate where to move the cursor
        let new_cursor_y = self.cursor.loc.y.saturating_add(self.size.h);
        if new_cursor_y >= self.len_lines() {
            // Cursor would be out of range (adjust to bottom of document)
            self.move_bottom();
            return;
        }
        self.cursor.loc.y = new_cursor_y;
        self.offset.y += self.size.h;
        // Clean up
        self.load_to(self.offset.y + self.size.h);
        self.cancel_selection();
    }

    /// Function to go to a specific position
    pub fn move_to(&mut self, loc: &Loc) {
        self.select_to(loc);
        self.old_cursor = self.loc().x;
        self.cancel_selection();
    }

    /// Function to go to a specific position
    pub fn select_to(&mut self, loc: &Loc) {
        self.select_to_y(loc.y);
        self.select_to_x(loc.x);
    }

    /// Function to go to a specific x position
    pub fn move_to_x(&mut self, x: usize) {
        self.select_to_x(x);
        self.cancel_selection();
    }

    /// Function to select to a specific x position
    pub fn select_to_x(&mut self, x: usize) {
        let line = self.line(self.loc().y).unwrap_or_default();
        // If the move position is out of bounds, move to the end of the line
        if line.chars().count() < x {
            let line = self.line(self.loc().y).unwrap_or_default();
            let length = line.chars().count();
            self.select_to_x(length);
            return;
        }
        // Update char position
        self.char_ptr = x;
        // Calculate display index
        let x = self.display_idx(&Loc::at(x, self.loc().y));
        // Move cursor
        self.cursor.loc.x = x;
        self.bring_cursor_in_viewport();
    }

    /// Function to go to a specific y position
    pub fn move_to_y(&mut self, y: usize) {
        self.select_to_y(y);
        self.cancel_selection();
    }

    /// Function to select to a specific y position
    pub fn select_to_y(&mut self, y: usize) {
        // Bounds checking
        self.cursor.loc.y = y.min(self.len_lines());
        // Load the destination line before snapping against its text and width maps.
        self.load_to(self.cursor.loc.y + 1);
        // Snap to end of line
        self.fix_dangling_cursor();
        // Ensure cursor isn't in the middle of a longer character
        self.fix_split();
        // Correct the character pointer
        self.update_char_ptr();
        self.bring_cursor_in_viewport();
    }

    /// Move the view down
    pub fn scroll_down(&mut self) {
        if self.offset.y >= self.len_lines().saturating_sub(self.size.h) {
            return;
        }
        self.offset.y += 1;
        self.load_to(self.offset.y + self.size.h);
    }

    /// Move the view up
    pub fn scroll_up(&mut self) {
        self.offset.y = self.offset.y.saturating_sub(1);
        self.load_to(self.offset.y + self.size.h);
    }

    /// Get the current position within the document, including offset
    #[must_use]
    pub const fn loc(&self) -> Loc {
        Loc {
            x: self.cursor.loc.x,
            y: self.cursor.loc.y,
        }
    }

    /// Get the current position within the document, with x being the character index
    #[must_use]
    pub const fn char_loc(&self) -> Loc {
        Loc {
            x: self.char_ptr,
            y: self.cursor.loc.y,
        }
    }

    /// If the cursor is within the viewport, this will return where it is relatively
    #[must_use]
    pub fn cursor_loc_in_screen(&self) -> Option<Loc> {
        if self.cursor.loc.x < self.offset.x {
            return None;
        }
        if self.cursor.loc.y < self.offset.y {
            return None;
        }
        let result = Loc {
            x: self.cursor.loc.x.saturating_sub(self.offset.x),
            y: self.cursor.loc.y.saturating_sub(self.offset.y),
        };
        if result.x > self.size.w || result.y >= self.size.h {
            return None;
        }
        Some(result)
    }

    /// Returns true if there is no active selection and vice versa
    #[must_use]
    pub fn is_selection_empty(&self) -> bool {
        self.char_loc() == self.selection_anchor()
    }

    /// Will return the bounds of the current active selection
    #[must_use]
    pub fn selection_loc_bound_disp(&self) -> (Loc, Loc) {
        let mut left = self.cursor.loc;
        let mut right = self.cursor.selection_end;
        // Convert into character indices
        if left > right {
            std::mem::swap(&mut left, &mut right);
        }
        (left, right)
    }

    /// Will return the bounds of the current active selection
    #[must_use]
    pub fn selection_loc_bound(&self) -> (Loc, Loc) {
        let cursor = self.char_loc();
        let anchor = self.selection_anchor();
        (cursor.min(anchor), cursor.max(anchor))
    }

    #[must_use]
    pub fn selection_anchor(&self) -> Loc {
        Loc::at(self.cursor.selection_char, self.cursor.selection_end.y)
    }

    /// Returns true if the provided location is within the current active selection
    #[must_use]
    pub fn is_loc_selected(&self, loc: Loc) -> bool {
        self.is_this_loc_selected(loc, self.selection_loc_bound())
    }

    /// Returns true if the provided location is within the provided selection argument
    #[must_use]
    pub fn is_this_loc_selected(&self, loc: Loc, selection_bound: (Loc, Loc)) -> bool {
        let (left, right) = selection_bound;
        left <= loc && loc < right
    }

    /// Returns true if the provided location is within the provided selection argument
    #[must_use]
    pub fn is_this_loc_selected_disp(&self, loc: Loc, selection_bound: (Loc, Loc)) -> bool {
        let (left, right) = selection_bound;
        left <= loc && loc < right
    }

    /// Will return the current active selection as a range over file characters
    #[must_use]
    pub fn selection_range(&self) -> Range<usize> {
        let (left, right) = self.selection_loc_bound();
        self.loc_to_file_pos(&left)..self.loc_to_file_pos(&right)
    }

    /// Will return the text contained within the current selection
    #[must_use]
    pub fn selection_text(&self) -> String {
        self.file.slice(self.selection_range()).to_string()
    }

    /// Delete the currently selected text
    pub fn remove_selection(&mut self) {
        if self.info.read_only || self.is_selection_empty() {
            return;
        }
        let range = self.selection_range();
        let start = range.start;
        self.edit_text(range, "", start);
    }

    /// Cancels the current selection
    pub fn cancel_selection(&mut self) {
        self.cursor.selection_end = self.cursor.loc;
        self.cursor.selection_char = self.char_ptr;
    }

    /// Create a new alternative cursor
    pub fn new_cursor(&mut self, loc: Loc) {
        if let Some(idx) = self.has_cursor(loc) {
            self.commit();
            self.secondary_cursors.remove(idx);
        } else if self.out_of_range(loc.x, loc.y).is_ok() {
            self.commit();
            self.secondary_cursors.push(loc);
        }
    }

    /// Clear all secondary cursors
    pub fn clear_cursors(&mut self) {
        if !self.secondary_cursors.is_empty() {
            self.commit();
            self.secondary_cursors.clear();
        }
    }

    /// Determine if there is a secondary cursor at a certain position
    #[must_use]
    pub fn has_cursor(&self, loc: Loc) -> Option<usize> {
        self.secondary_cursors.iter().position(|c| *c == loc)
    }
}
