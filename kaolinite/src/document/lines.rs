use crate::event::{Error, Result};
use crate::utils::{split_line_ending, trim};
use crate::{Document, Loc};
use std::borrow::Cow;

impl Document {
    /// Get the line at a specified index
    #[must_use]
    pub fn line(&self, line: usize) -> Option<String> {
        self.lines.get(line).cloned()
    }

    /// Read a line without preparing it or the lines before it for display.
    #[must_use]
    pub fn read_line(&self, index: usize) -> Option<Cow<'_, str>> {
        if let Some(line) = self.lines.get(index) {
            return Some(Cow::Borrowed(line));
        }
        let slice = self.file.get_line(index)?;
        Some(match Cow::from(slice) {
            Cow::Borrowed(line) => Cow::Borrowed(split_line_ending(line).0),
            Cow::Owned(mut line) => {
                line.truncate(split_line_ending(&line).0.len());
                Cow::Owned(line)
            }
        })
    }

    /// Get the line at a specified index and trim it
    #[must_use]
    pub fn line_trim(&self, line: usize, start: usize, length: usize) -> Option<String> {
        let line = self.lines.get(line)?;
        Some(trim(line, start, length, self.tab_width))
    }

    /// Returns the number of lines in the document
    #[must_use]
    pub fn len_lines(&self) -> usize {
        self.file.len_lines().saturating_sub(1) + usize::from(self.info.eol)
    }

    /// Evaluate the line number text for a specific line
    #[must_use]
    pub fn line_number(&self, request: usize) -> String {
        let total = self.len_lines().to_string().len();
        let num = if request + 1 > self.len_lines() {
            "~".to_string()
        } else {
            (request + 1).to_string()
        };
        format!("{}{}", " ".repeat(total.saturating_sub(num.len())), num)
    }

    /// Swap a line upwards
    /// # Errors
    /// When out of bounds
    pub fn swap_line_up(&mut self) -> Result<()> {
        let y = self.loc().y.checked_sub(1).ok_or(Error::OutOfRange)?;
        self.swap_adjacent_lines(y, y)
    }

    /// Swap a line downwards
    /// # Errors
    /// When out of bounds
    pub fn swap_line_down(&mut self) -> Result<()> {
        let y = self.loc().y;
        self.swap_adjacent_lines(y, y + 1)
    }

    /// Swap text while leaving the line separators in their original positions.
    fn swap_adjacent_lines(&mut self, first: usize, destination: usize) -> Result<()> {
        self.ensure_writable()?;
        let cursor = self.char_loc();
        let second = first + 1;
        self.out_of_range(0, second)?;
        let left = self.read_line(first).ok_or(Error::OutOfRange)?;
        let right = self.read_line(second).ok_or(Error::OutOfRange)?;
        let separator = self.line_ending(first).ok_or(Error::OutOfRange)?;
        let start = self.file.line_to_char(first);
        let end = self.file.line_to_char(second) + right.chars().count();
        let replaced = format!("{right}{separator}{left}");
        let row = if destination == first {
            start
        } else {
            start + right.chars().count() + separator.chars().count()
        };
        self.edit_text(start..end, &replaced, row + cursor.x);
        Ok(())
    }

    /// Select a line at a location
    pub fn select_line_at(&mut self, y: usize) {
        let len = self.lines.get(y).map_or(0, |line| line.chars().count());
        self.move_to(&Loc { x: 0, y });
        self.select_to(&Loc { x: len, y });
    }
}
