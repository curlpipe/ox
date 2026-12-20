use crate::event::{Error, Result};
use crate::map::form_width_maps;
use crate::utils::{get_range, soft_tab_at, split_line_ending};
use crate::{Document, Loc};
use std::ops::{Range, RangeBounds};

impl Document {
    /// Insert text as supplied, including its original line endings.
    ///
    /// # Errors
    /// Returns an error for a read-only document or an invalid location.
    pub fn insert(&mut self, loc: &Loc, text: &str) -> Result<()> {
        self.ensure_writable()?;
        if loc.x == 0 && loc.y == self.len_lines() {
            let start = self.file.len_chars();
            let mut insertion = String::new();
            if self.info.eol && !text.is_empty() {
                insertion.push_str(self.preferred_line_ending(loc.y));
            }
            insertion.push_str(text);
            self.edit_text(start..start, &insertion, start + insertion.chars().count());
            return Ok(());
        }
        let start = self.edit_position(*loc)?;
        self.edit_text(start..start, text, start + text.chars().count());
        Ok(())
    }

    /// Delete text, treating a single backspaced space at an indent boundary as a soft tab.
    ///
    /// # Errors
    /// Returns an error for a read-only document or an invalid range.
    pub fn delete_with_tab(&mut self, loc: &Loc, text: &str) -> Result<()> {
        let end = loc.x.checked_add(text.chars().count()).ok_or(Error::OutOfRange)?;
        let start = if text == " " && !self.in_redo {
            self.read_line(loc.y)
                .and_then(|line| {
                    end.checked_sub(self.tab_width)
                        .filter(|&start| soft_tab_at(&line, start, self.tab_width))
                })
                .unwrap_or(loc.x)
        } else {
            loc.x
        };
        self.delete_exact(loc.y, start..end)
    }

    /// Delete a range using Kaolinite's existing range-bound convention.
    ///
    /// # Errors
    /// Returns an error for a read-only document or an invalid range.
    pub fn delete<R: RangeBounds<usize>>(&mut self, range: R, y: usize) -> Result<()> {
        let length = self.read_line(y).ok_or(Error::OutOfRange)?.chars().count();
        let (start, end) = get_range(&range, 0, length);
        self.delete_exact(y, start..end)
    }

    /// Delete exactly the given half-open range of characters on a line.
    pub fn delete_exact(&mut self, y: usize, range: Range<usize>) -> Result<()> {
        let start = self.edit_position(Loc::at(range.start, y))?;
        let end = self.edit_position(Loc::at(range.end, y))?;
        if start > end {
            return Err(Error::OutOfRange);
        }
        self.edit_text(start..end, "", start);
        Ok(())
    }

    /// Insert a line using the neighbouring line ending. Appending to an
    /// unterminated last line preserves the absence of a final newline.
    ///
    /// # Errors
    /// Returns an error for a read-only document or an invalid line index.
    pub fn insert_line(&mut self, y: usize, contents: String) -> Result<()> {
        self.ensure_writable()?;
        if y > self.len_lines() {
            return Err(Error::OutOfRange);
        }

        let ending = self.preferred_line_ending(y);
        let mut start = self.file.line_to_char(y);
        let mut text = String::with_capacity(contents.len() + ending.len());
        let append_to_unterminated = y == self.len_lines() && self.info.eol;
        if append_to_unterminated {
            start = self.file.len_chars();
            text.push_str(ending);
        }
        let cursor = start + text.chars().count();
        text.push_str(&contents);
        if !append_to_unterminated {
            text.push_str(ending);
        }
        self.edit_text(start..start, &text, cursor);
        Ok(())
    }

    /// Remove a line and its separator, including an unterminated final line.
    ///
    /// # Errors
    /// Returns an error for a read-only document or an invalid line index.
    pub fn delete_line(&mut self, y: usize) -> Result<()> {
        self.ensure_writable()?;
        self.out_of_range(0, y)?;
        let mut start = self.file.line_to_char(y);
        let end = self.file.line_to_char(y + 1);
        if self.info.eol && y > 0 && y + 1 == self.len_lines() {
            let ending = self.line_ending(y - 1).unwrap_or_default();
            start -= ending.chars().count();
        }
        self.edit_text(start..end, "", start);
        Ok(())
    }

    /// Split a line in half, putting the right hand side below on a new line.
    /// For when the return key is pressed.
    /// Use the neighbouring line ending as the separator.
    ///
    /// # Errors
    /// Returns an error for a read-only document or an invalid location.
    pub fn split_down(&mut self, loc: &Loc) -> Result<()> {
        let start = self.edit_position(*loc)?;
        let ending = self.preferred_line_ending(loc.y);
        self.edit_text(start..start, ending, start + ending.chars().count());
        Ok(())
    }

    /// Remove the separator after the specified line and append the next line's text to it.
    /// For when backspace is pressed on the start of a line.
    ///
    /// # Errors
    /// Returns an error for a read-only document or when either line is absent.
    pub fn splice_up(&mut self, y: usize) -> Result<()> {
        self.ensure_writable()?;
        let next = y.checked_add(1).ok_or(Error::OutOfRange)?;
        if next >= self.file.len_lines() {
            return Err(Error::OutOfRange);
        }
        let end = self.file.line_to_char(next);
        let ending = self.line_ending(y).ok_or(Error::OutOfRange)?;
        let start = end - ending.chars().count();
        self.edit_text(start..end, "", start);
        Ok(())
    }

    /// Validate an editable location and convert it to an absolute rope offset.
    pub fn edit_position(&self, loc: Loc) -> Result<usize> {
        self.ensure_writable()?;
        self.out_of_range(loc.x, loc.y)?;
        Ok(self.loc_to_file_pos(&loc))
    }

    /// Reject direct edits as well as event-driven edits on read-only documents.
    pub fn ensure_writable(&self) -> Result<()> {
        if self.info.read_only {
            Err(Error::ReadOnlyFile)
        } else {
            Ok(())
        }
    }

    /// Return the exact separator stored on this line.
    pub fn line_ending(&self, y: usize) -> Option<&'static str> {
        let line = self.file.get_line(y)?;
        let mut chars = line.chars_at(line.len_chars());
        Some(match chars.prev()? {
            '\n' if chars.prev() == Some('\r') => "\r\n",
            '\n' => "\n",
            '\r' => "\r",
            '\u{b}' => "\u{b}",
            '\u{c}' => "\u{c}",
            '\u{85}' => "\u{85}",
            '\u{2028}' => "\u{2028}",
            '\u{2029}' => "\u{2029}",
            _ => return None,
        })
    }

    /// Choose the current separator, or the previous one for an unterminated line.
    fn preferred_line_ending(&self, y: usize) -> &'static str {
        (0..=y).rev().find_map(|row| self.line_ending(row))
            .unwrap_or(if self.info.crlf { "\r\n" } else { "\n" })
    }

    /// Update the final-line flag from the current rope, including after undo.
    pub fn update_eol(&mut self) {
        self.info.eol = self.file.line(self.file.len_lines() - 1).len_chars() != 0;
    }

    /// Apply a validated rope edit and update the affected display cache.
    pub fn edit_text(&mut self, range: Range<usize>, text: &str, cursor: usize) {
        if range.is_empty() && text.is_empty() {
            self.move_to_file_char(cursor);
            return;
        }
        // Keep the original contents available for undo before the first edit.
        if self.event_mgmt.history.is_empty() {
            self.commit();
        }
        let first = self.file.char_to_line(range.start);
        let old_end = self.file.char_to_line(range.end);
        let old_count = self.file.len_lines();
        let prepared = self.info.loaded_to;
        // A new CRLF at this boundary can change the preceding cached line.
        let previous_cr = range.start > 0 && self.file.char(range.start - 1) == '\r';
        let joins_crlf = previous_cr && self.file.line_to_char(first) == range.start;
        let start = range.start;
        // Cursor placement can change since the last commit without changing the text.
        if let Some(ptr) = self.event_mgmt.ptr {
            let branching = ptr + 1 < self.event_mgmt.history.len();
            let snapshot = &mut self.event_mgmt.history[ptr];
            if snapshot.content.is_instance(&self.file) {
                // An abandoned branch must not reselect text on a different line.
                if branching && (snapshot.cursor.loc.y != snapshot.cursor.selection_end.y
                    || snapshot.char_ptr != snapshot.cursor.selection_char)
                {
                    snapshot.cursor = self.cursor;
                    snapshot.char_ptr = self.char_ptr;
                }
                snapshot.secondary_cursors.clone_from(&self.secondary_cursors);
            }
        }
        let mut cursor_offsets = Vec::new();
        if !self.secondary_cursors.is_empty() {
            let inserted = text.chars().count();
            for loc in &self.secondary_cursors {
                let offset = match self.file.get_line(loc.y) {
                    Some(line) => self.file.line_to_char(loc.y) + loc.x.min(line.len_chars()),
                    None => self.file.len_chars(),
                };
                cursor_offsets.push(if offset >= range.end {
                    offset - range.len() + inserted
                } else if offset >= start {
                    start
                } else {
                    offset
                });
            }
        }
        if !range.is_empty() {
            self.file.remove(range);
        }
        if !text.is_empty() {
            self.file.insert(start, text);
        }
        let new_count = self.file.len_lines();
        if old_count != new_count || old_end + 1 == old_count {
            self.update_eol();
        }

        // Most edits only require refreshing one line's text and width maps.
        if first == old_end && old_count == new_count && !joins_crlf {
            if first < prepared {
                self.refresh_cached_line(first);
            }
        } else if first < prepared || joins_crlf {
            let dirty = first.saturating_sub(usize::from(joins_crlf));
            let old_suffix = old_end.saturating_add(1);
            let shifted = |index: usize| {
                index
                    .saturating_sub(old_count.saturating_sub(new_count))
                    .saturating_add(new_count.saturating_sub(old_count))
            };
            // Unchanged cached suffix lines only need new row numbers.
            if old_suffix < prepared && !joins_crlf {
                let new_suffix = shifted(old_suffix);
                let tail = self.lines.split_off(old_suffix);
                self.lines.truncate(dirty);
                for map in [&mut self.dbl_map, &mut self.tab_map, &mut self.zero_map] {
                    let mut moved = Vec::new();
                    map.map.retain(|&line, entries| {
                        if line >= old_suffix {
                            moved.push((shifted(line), std::mem::take(entries)));
                        }
                        line < dirty
                    });
                    map.map.extend(moved);
                }
                self.info.loaded_to = self.lines.len();
                // Prepare the changed rows before reattaching the cached suffix.
                self.load_to(new_suffix);
                self.lines.extend(tail);
                self.info.loaded_to = self.lines.len();
            } else {
                self.lines.truncate(dirty);
                self.dbl_map.map.retain(|&line, _| line < dirty);
                self.tab_map.map.retain(|&line, _| line < dirty);
                self.zero_map.map.retain(|&line, _| line < dirty);
                self.info.loaded_to = self.lines.len();
                self.load_to(shifted(prepared));
            }
        }

        self.event_mgmt.last_edit = Some(std::time::Instant::now());
        self.move_to_file_char(cursor);
        for (loc, offset) in self.secondary_cursors.iter_mut().zip(cursor_offsets) {
            let y = self.file.char_to_line(offset);
            *loc = Loc::at(offset - self.file.line_to_char(y), y);
        }
    }

    /// Map an absolute rope offset back to a prepared cursor position.
    fn move_to_file_char(&mut self, index: usize) {
        let index = index.min(self.file.len_chars());
        let y = self.file.char_to_line(index);
        self.load_to(y + 1);
        let x = (index - self.file.line_to_char(y)).min(self.lines[y].chars().count());
        self.move_to(&Loc::at(x, y));
        self.old_cursor = self.loc().x;
    }

    /// Refresh line text and all width exceptions after a same-line edit.
    fn refresh_cached_line(&mut self, y: usize) {
        let line = self.file.line(y);
        let cached = &mut self.lines[y];
        cached.clear();
        cached.reserve(line.len_bytes());
        cached.extend(line.chunks());
        cached.truncate(split_line_ending(cached).0.len());
        let (wide, tabs, zero) = form_width_maps(cached, self.tab_width);
        for (map, entries) in [
            (&mut self.dbl_map, wide),
            (&mut self.tab_map, tabs),
            (&mut self.zero_map, zero),
        ] {
            map.delete(y);
            map.insert(y, entries);
        }
    }
}
