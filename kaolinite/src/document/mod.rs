/// document.rs - has Document, for opening, editing and saving documents
use crate::event::{Error, Event, EventMgmt, Result};
use crate::map::CharMap;
use crate::searching::{Match, Searcher};
use crate::utils::{modeline, width, Loc, Size};
use ropey::Rope;
use std::path::Path;

pub mod cursor;
pub mod disk;
pub mod editing;
pub mod lines;
pub mod words;

pub use cursor::Cursor;
pub use disk::DocumentInfo;

/// A document struct manages a file.
/// It has tools to read, write and traverse a document.
/// The rope holds the full document. Display text and width maps are prepared on demand.
/// To start executing events, remember to use the `Document::exe` function and check out
/// the documentation for `Event` to learn how to form editing events.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Document {
    /// The file name of the document opened
    pub file_name: Option<String>,
    disk_stamp: Option<(u64, std::time::SystemTime)>,
    /// The rope of the document to facilitate reading and writing to disk
    pub file: Rope,
    /// Cache of all the loaded lines in this document
    pub lines: Vec<String>,
    /// Stores information about the underlying file
    pub info: DocumentInfo,
    /// Stores the locations of double width characters
    pub dbl_map: CharMap,
    /// Stores the locations of tab characters
    pub tab_map: CharMap,
    /// Stores zero-width character positions, such as combining accents.
    pub zero_map: CharMap,
    /// Contains the size of this document for purposes of offset
    pub size: Size,
    /// Contains the cursor data structure
    pub cursor: Cursor,
    /// Contains the offset (scrolling for longer documents)
    pub offset: Loc,
    /// Keeps track of where the character pointer is
    pub char_ptr: usize,
    /// Manages events, for the purpose of undo and redo
    pub event_mgmt: EventMgmt,
    /// Storage of the old cursor x position (to snap back to)
    pub old_cursor: usize,
    /// Flag for if the editor is currently in a redo action
    pub in_redo: bool,
    /// The number of spaces a tab should be rendered as
    pub tab_width: usize,
    /// Secondary cursor (for multi-cursors)
    pub secondary_cursors: Vec<Loc>,
}

impl Document {
    /// Determine the file type of this file (represented by an extension)
    #[allow(clippy::missing_panics_doc)]
    #[must_use]
    pub fn get_file_type(&self) -> Option<&str> {
        let mut result = None;
        // Try to use modeline first off
        if let Some(first_line) = self.lines.first() {
            result = modeline(first_line);
        }
        // If an extension is available, use that instead
        if let Some(file_name) = &self.file_name {
            if let Some(extension) = Path::new(file_name).extension() {
                result = extension.to_str();
            }
        }
        result
    }

    /// Sets the tab display width measured in spaces, default being 4
    pub fn set_tab_width(&mut self, tab_width: usize) {
        let tab_width = tab_width.max(1);
        if self.tab_width == tab_width {
            return;
        }
        let selection_end = self.cursor.selection_end;
        let end = Loc::at(self.character_idx(&selection_end), selection_end.y);
        let cursor = self.char_loc();
        self.tab_width = tab_width;
        self.reload_lines();
        self.cursor.loc.x = self.display_idx(&cursor);
        self.cursor.selection_end.x = self.display_idx(&end);
        self.old_cursor = self.cursor.loc.x;
    }

    /// Execute an event, registering it in the undo / redo.
    /// You should always edit a document through this method to ensure undo and redo work.
    /// # Errors
    /// Will return an error if the event was unable to be completed.
    pub fn exe(&mut self, ev: Event) -> Result<()> {
        if !self.info.read_only {
            self.forth(ev.clone())?;
            self.event_mgmt.last_event = Some(ev);
        }
        self.cancel_selection();
        Ok(())
    }

    /// Undo the last patch in the document.
    /// # Errors
    /// Will return an error if any of the events failed to be reversed.
    pub fn undo(&mut self) -> Result<()> {
        if self.info.read_only {
            return Ok(());
        }
        if let Some(s) = self.event_mgmt.undo(self.take_snapshot()) {
            self.apply_snapshot(s);
        }
        Ok(())
    }

    /// Redo the last patch in the document.
    /// # Errors
    /// Will return an error if any of the events failed to be re-executed.
    pub fn redo(&mut self) -> Result<()> {
        if self.info.read_only {
            return Ok(());
        }
        if let Some(s) = self.event_mgmt.redo(&self.take_snapshot()) {
            self.apply_snapshot(s);
        }
        Ok(())
    }

    /// Handle an editing event, use the method `exe` for executing events.
    /// # Errors
    /// Returns an error if there is a problem with the specified operation.
    pub fn forth(&mut self, ev: Event) -> Result<()> {
        // Perform the event
        match ev {
            Event::Insert(loc, ch) => self.insert(&loc, &ch),
            Event::Delete(loc, st) => self.delete_with_tab(&loc, &st),
            Event::InsertLine(loc, st) => self.insert_line(loc, st),
            Event::DeleteLine(loc, _) => self.delete_line(loc),
            Event::SplitDown(loc) => self.split_down(&loc),
            Event::SpliceUp(loc) => self.splice_up(loc.y),
        }
    }

    /// Takes a loc and converts it into a char index for ropey
    #[must_use]
    pub fn loc_to_file_pos(&self, loc: &Loc) -> usize {
        self.file.line_to_char(loc.y) + loc.x
    }

    /// Find the next match. Prepare its line for editing only if a match is found.
    pub fn next_match(&mut self, regex: &str, inc: usize) -> Option<Match> {
        let re = regex::Regex::new(regex).ok()?;
        let cursor = self.char_loc();
        for y in cursor.y..self.len_lines() {
            let line = self.read_line(y)?;
            let start = if y == cursor.y {
                let x = cursor.x.saturating_add(inc);
                if x > line.chars().count() {
                    continue;
                }
                Searcher::char_to_raw(x, &line)
            } else {
                0
            };
            // Keep the whole line so anchors and word boundaries retain context.
            if let Some(found) = re.find_at(&line, start) {
                let mut result = Searcher::character_match(found, &line);
                result.loc.y = y;
                self.load_to(y + 1);
                return Some(result);
            }
        }
        None
    }

    /// Find the last match starting strictly before the cursor, including overlaps.
    pub fn prev_match(&mut self, regex: &str) -> Option<Match> {
        let re = regex::Regex::new(regex).ok()?;
        let cursor = self.char_loc();
        for y in (0..self.len_lines().min(cursor.y + 1)).rev() {
            let line = self.read_line(y)?;
            let limit = if y == cursor.y {
                Searcher::char_to_raw(cursor.x, &line)
            } else {
                line.len() + 1
            };
            let mut previous = re.find_iter(&line).take_while(|m| m.start() < limit).last();
            // On this line Right can step into an overlapping occurrence.
            // Retrace those starts without splitting a greedy match on earlier rows.
            while y == cursor.y && let Some(hit) = previous {
                let Some(ch) = line[hit.start()..].chars().next() else { break };
                let start = hit.start() + ch.len_utf8();
                if start >= limit || start >= hit.end() {
                    break;
                }
                let Some(next) = re.find_at(&line, start) else { break };
                if next.start() >= limit || next.end() <= hit.end() {
                    break;
                }
                previous = Some(next);
            }
            if let Some(found) = previous {
                let mut result = Searcher::character_match(found, &line);
                result.loc.y = y;
                return Some(result);
            }
        }
        None
    }

    /// Replace a specific part of the document with another string.
    /// # Errors
    /// Will error if the replacement failed to be executed.
    pub fn replace(&mut self, loc: Loc, target: &str, into: &str) -> Result<()> {
        let start = self.edit_position(loc)?;
        let count = target.chars().count();
        let end = start.checked_add(count).ok_or(Error::OutOfRange)?;
        let end_x = loc.x.checked_add(count).ok_or(Error::OutOfRange)?;
        // A multiline replacement must match the stored text, including its separators.
        if self.out_of_range(end_x, loc.y).is_err()
            && self.file.get_slice(start..end).is_none_or(|text| text != target)
        {
            return Err(Error::OutOfRange);
        }
        self.edit_text(start..end, into, start + into.chars().count());
        Ok(())
    }

    /// Replace all instances of a regex with another string
    pub fn replace_all(&mut self, target: &str, into: &str) {
        if self.info.read_only {
            return;
        }
        let Ok(re) = regex::Regex::new(target) else { return };
        self.commit();
        for y in (0..self.len_lines()).rev() {
            let Some(line) = self.read_line(y) else { continue };
            let replaced = re.replace_all(&line, into);
            if replaced != line {
                let start = self.file.line_to_char(y);
                let end = start + line.chars().count();
                let text = replaced.into_owned();
                self.edit_text(start..end, &text, start);
            }
        }
    }

    /// Brings the cursor into the viewport so it can be seen
    pub fn bring_cursor_in_viewport(&mut self) {
        if self.offset.y > self.cursor.loc.y {
            self.offset.y = self.cursor.loc.y;
        }
        if self.offset.y + self.size.h <= self.cursor.loc.y {
            self.offset.y = self.cursor.loc.y.saturating_sub(self.size.h) + 1;
        }
        if self.offset.x > self.cursor.loc.x {
            self.offset.x = self.cursor.loc.x;
        }
        if self.offset.x + self.size.w <= self.cursor.loc.x {
            self.offset.x = self.cursor.loc.x.saturating_sub(self.size.w) + 1;
        }
        self.load_to(self.offset.y + self.size.h);
    }

    /// Determines if specified coordinates are out of range of the document.
    /// # Errors
    /// Returns an error when the given coordinates are out of range.
    pub fn out_of_range(&self, x: usize, y: usize) -> Result<()> {
        if y >= self.len_lines() || self.read_line(y).is_none_or(|line| x > line.chars().count()) {
            return Err(Error::OutOfRange);
        }
        Ok(())
    }

    /// Determines if a range is in range of the document.
    /// # Errors
    /// Returns an error when the given range is out of range.
    pub fn valid_range(&self, start: usize, end: usize, y: usize) -> Result<()> {
        self.out_of_range(start, y)?;
        self.out_of_range(end, y)?;
        if start > end {
            return Err(Error::OutOfRange);
        }
        Ok(())
    }

    /// Calculate the character index from the display index on a certain line
    /// Call load_to first for rows whose tab and Unicode widths need to be accounted for.
    #[must_use]
    pub fn character_idx(&self, loc: &Loc) -> usize {
        let mut idx = loc.x;
        // Account for double width characters
        idx = idx.saturating_sub(self.dbl_map.count(loc, true).unwrap_or(0));
        // Account for tab characters
        let tabs_behind = self.tab_map.count(loc, true).unwrap_or(0);
        idx = if let Some(inner_idx) = self.tab_map.inside(self.tab_width, loc.x, loc.y) {
            // Display index is within a tab, account for it properly
            let existing_tabs = tabs_behind.saturating_sub(1) * self.tab_width.saturating_sub(1);
            idx.saturating_sub(existing_tabs + inner_idx)
        } else {
            // Display index isn't in a tab
            idx.saturating_sub(tabs_behind * self.tab_width.saturating_sub(1))
        };
        // Keep the start of the line reachable even when it begins with a zero-width character.
        if loc.x == 0 {
            return idx;
        }
        idx + self.zero_map.get(loc.y).map_or(0, |entries| {
            entries.partition_point(|&(display, _)| display <= loc.x)
        })
    }

    /// Calculate the display index from the character index on a certain line
    fn display_idx(&self, loc: &Loc) -> usize {
        let mut idx = loc.x;
        // Account for double width characters
        idx += self.dbl_map.count(loc, false).unwrap_or(0);
        // Account for tab characters
        idx += self.tab_map.count(loc, false).unwrap_or(0) * self.tab_width.saturating_sub(1);
        idx.saturating_sub(self.zero_map.count(loc, false).unwrap_or(0))
    }

    /// A utility function to update the character pointer when moving up or down
    fn update_char_ptr(&mut self) {
        self.char_ptr = self.character_idx(&self.loc());
    }

    /// A utility function to make sure the cursor doesn't go out of range when moving
    fn fix_dangling_cursor(&mut self) {
        if let Some(line) = self.lines.get(self.loc().y) {
            if self.loc().x > width(line, self.tab_width) {
                self.select_to_x(line.chars().count());
            }
        } else {
            self.select_home();
        }
    }

    /// Fixes double width and tab boundary issues
    fn fix_split(&mut self) {
        let mut magnitude = 0;
        let Loc { x, y } = self.loc();
        if let Some(map) = self.dbl_map.get(y) {
            let last_dbl = self
                .dbl_map
                .count(&self.loc(), true)
                .unwrap()
                .saturating_sub(1);
            let start = map[last_dbl].0;
            if x == start + 1 {
                magnitude += 1;
            }
        }
        if let Some(map) = self.tab_map.get(y) {
            let last_tab = self
                .tab_map
                .count(&self.loc(), true)
                .unwrap()
                .saturating_sub(1);
            let start = map[last_tab].0;
            let range = start..start + self.tab_width;
            if range.contains(&x) {
                magnitude += x.saturating_sub(start);
            }
        }
        self.cursor.loc.x = self.cursor.loc.x.saturating_sub(magnitude);
    }

    /// Determine if a character at a certain location is a double width character.
    /// x is the display index.
    #[must_use]
    pub fn is_dbl_width(&self, y: usize, x: usize) -> bool {
        if let Some(line) = self.dbl_map.get(y) {
            line.iter().any(|i| x == i.1)
        } else {
            false
        }
    }

    /// Determine if a character at a certain location is a tab character.
    /// x is the display index.
    #[must_use]
    pub fn is_tab(&self, y: usize, x: usize) -> bool {
        if let Some(line) = self.tab_map.get(y) {
            line.iter().any(|i| x == i.1)
        } else {
            false
        }
    }

    /// Determine the width of a character at a certain location
    #[must_use]
    pub fn width_of(&self, y: usize, x: usize) -> usize {
        if self.is_dbl_width(y, x) {
            2
        } else if self.is_tab(y, x) {
            self.tab_width
        } else if self.zero_map.get(y).is_some_and(|line| {
            line.iter().any(|&(_, character)| x == character)
        }) {
            0
        } else {
            1
        }
    }

    /// Commit a change to the undo management system
    pub fn commit(&mut self) {
        let s = self.take_snapshot();
        self.event_mgmt.commit(s);
    }

    /// Completely reload the file
    pub fn reload_lines(&mut self) {
        let to = std::mem::take(&mut self.info.loaded_to);
        self.lines.clear();
        self.dbl_map.map.clear();
        self.tab_map.map.clear();
        self.zero_map.map.clear();
        self.load_to(to);
    }
}
