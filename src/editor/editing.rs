/// General functions for editing a document
use crate::error::Result;
use kaolinite::event::Event;
use kaolinite::utils::Loc;

use super::Editor;

impl Editor {
    /// Execute an edit event
    pub fn exe(&mut self, ev: Event) -> Result<()> {
        self.execute_edit(ev, false)
    }

    /// Execute an edit with the usual undo grouping. Forward delete edits the
    /// selected character without consuming indentation behind the cursor.
    fn execute_edit(&mut self, ev: Event, forward_delete: bool) -> Result<()> {
        if self.try_doc().is_some() {
            let multi_cursors = !self.try_doc().unwrap().secondary_cursors.is_empty();
            if !(self.plugin_active || self.macro_man.playing || multi_cursors) {
                let last_ev = self.try_doc().unwrap().event_mgmt.last_event.as_ref();
                // If last event is present and the same as this one, commit
                let event_type_differs = last_ev.map(|e1| e1.same_type(&ev)) != Some(true);
                // If last event is present and on a different line from the previous, commit
                let event_on_different_line =
                    last_ev.map(|e| e.loc().y == ev.loc().y) != Some(true);
                // Commit if necessary
                if event_type_differs || event_on_different_line {
                    self.try_doc_mut().unwrap().commit();
                }
            } else if self.try_doc().unwrap().event_mgmt.history.is_empty() {
                // If there is no initial commit and a plug-in changes things without commiting
                // It can cause the initial state of the document to be lost
                // This condition makes sure there is a copy to go back to if this is the case
                self.try_doc_mut().unwrap().commit();
            }
            let doc = self.try_doc_mut().unwrap();
            match ev {
                Event::Delete(loc, ref text) if forward_delete && !doc.info.read_only => {
                    doc.replace(loc, text, "")?;
                    doc.event_mgmt.last_event = Some(ev);
                }
                _ => doc.exe(ev)?,
            }
        }
        Ok(())
    }

    /// Insert a character into the document, creating a new row if editing
    /// on the last line of the document
    pub fn character(&mut self, ch: char) -> Result<()> {
        let Some(doc) = self.try_doc() else {
            return Ok(());
        };

        // Work out if selection replacement is needed and handle new row creation in an empty document
        let replace_selection = !doc.is_selection_empty() && !doc.info.read_only;
        let creating_row = !replace_selection && doc.loc().y == doc.len_lines();
        if !replace_selection {
            self.new_row()?;
        }

        // Redirect any newlines to the enter function
        if ch == '\n' {
            return self.enter();
        }

        // Replace the text that was selected
        let text = ch.to_string();
        if replace_selection {
            let playing = self.macro_man.playing;
            let doc = self.try_doc_mut().unwrap();
            if !playing {
                doc.commit();
            }
            let loc = doc.selection_loc_bound().0;
            doc.replace(loc, &doc.selection_text(), &text)?;
            doc.event_mgmt.last_event = Some(Event::Insert(loc, text));
            self.reload_highlight();
            return Ok(());
        }

        // Perform the insertion event
        let loc = self.try_doc().unwrap().char_loc();
        let insert = Event::Insert(loc, text);
        if creating_row {
            // The automatic row and its first character are one edit.
            self.try_doc_mut().unwrap().exe(insert)?;
        } else {
            self.exe(insert)?;
        }
        if let Some(file) = self.files.get_mut(self.ptr.clone()) {
            if !file.doc.info.read_only {
                file.highlighter.edit(loc.y, &file.doc.lines[loc.y]);
            }
        }
        Ok(())
    }

    /// Handle the return key
    pub fn enter(&mut self) -> Result<()> {
        let playing = self.macro_man.playing;
        if let Some(doc) = self.try_doc_mut() {
            // Handle the case where some text is selected
            if !doc.is_selection_empty() && !doc.info.read_only {
                if !playing {
                    doc.commit();
                }
                let loc = doc.selection_loc_bound().0;
                let ending = doc.line_ending(loc.y)
                    .or_else(|| loc.y.checked_sub(1).and_then(|y| doc.line_ending(y)))
                    .unwrap_or("\n");
                doc.replace(loc, &doc.selection_text(), ending)?;
                if !playing {
                    doc.commit();
                }
                self.reload_highlight();
                return Ok(());
            }
            // Perform the changes
            if doc.loc().y == doc.len_lines() {
                // Enter pressed on the empty line at the bottom of the document
                self.new_row()?;
            } else {
                // Enter pressed in the start, middle or end of the line
                let loc = doc.char_loc();
                self.exe(Event::SplitDown(loc))?;
                if let Some(file) = self.files.get_mut(self.ptr.clone()) {
                    if !file.doc.info.read_only {
                        let line = &file.doc.lines[loc.y + 1];
                        file.highlighter.insert_line(loc.y + 1, line);
                        let line = &file.doc.lines[loc.y];
                        file.highlighter.edit(loc.y, line);
                    }
                }
            }
        }
        Ok(())
    }

    /// Handle the backspace key
    pub fn backspace(&mut self) -> Result<()> {
        let playing = self.macro_man.playing;
        if self.try_doc().is_some() {
            let doc = self.try_doc().unwrap();
            if !doc.is_selection_empty() && !doc.info.read_only {
                // Removing a selection is significant and worth an undo commit
                let doc = self.try_doc_mut().unwrap();
                if !playing {
                    doc.commit();
                }
                doc.remove_selection();
                if !playing {
                    doc.commit();
                }
                self.reload_highlight();
                return Ok(());
            }
            let doc = self.try_doc().unwrap();
            let c = doc.char_ptr;
            let on_first_line = doc.loc().y == 0;
            let out_of_range = doc.out_of_range(0, doc.loc().y).is_err();
            if c == 0 && !on_first_line && out_of_range && doc.loc().y < doc.file.len_lines() {
                // The empty rope line after a final separator is still a valid join target.
                self.exe(Event::SpliceUp(Loc::at(0, doc.loc().y - 1)))?;
                self.reload_highlight();
                return Ok(());
            }
            if c == 0 && !on_first_line && !out_of_range {
                // Backspace was pressed on the start of the line, move line to the top
                self.new_row()?;
                let mut loc = self.try_doc().unwrap().char_loc();
                let file = self.files.get_mut(self.ptr.clone()).unwrap();
                if !file.doc.info.read_only {
                    self.highlighter().remove_line(loc.y);
                }
                loc.y = loc.y.saturating_sub(1);
                let file = self.files.get_mut(self.ptr.clone()).unwrap();
                loc.x = file.doc.line(loc.y).unwrap().chars().count();
                self.exe(Event::SpliceUp(loc))?;
                let file = self.files.get_mut(self.ptr.clone()).unwrap();
                let line = &file.doc.lines[loc.y];
                if !file.doc.info.read_only {
                    file.highlighter.edit(loc.y, line);
                }
            } else if c > 0 {
                self.delete_grapheme(c - 1, false)?;
            }
        }
        Ok(())
    }

    /// Delete the character in place
    pub fn delete(&mut self) -> Result<()> {
        if let Some(doc) = self.try_doc() {
            // Delete during a selection should match the behaviour of backspace
            if !doc.is_selection_empty() && !doc.info.read_only {
                return self.backspace();
            }
            self.delete_grapheme(doc.char_ptr, true)?;
        }
        Ok(())
    }

    fn delete_grapheme(&mut self, x: usize, forward: bool) -> Result<()> {
        let doc = self.try_doc().unwrap();
        let range = doc.grapheme_range(x);
        if range.is_empty() || doc.info.read_only {
            return Ok(());
        }
        let loc = Loc::at(range.start, doc.loc().y);
        let text = doc.lines[loc.y].chars().skip(range.start).take(range.len()).collect();
        self.execute_edit(Event::Delete(loc, text), forward)?;
        let file = self.files.get_mut(&self.ptr).unwrap();
        file.highlighter.edit(loc.y, &file.doc.lines[loc.y]);
        Ok(())
    }

    /// Insert a new row at the end of the document if the cursor is on it
    fn new_row(&mut self) -> Result<()> {
        if self.try_doc().is_some() {
            let doc = self.try_doc().unwrap();
            if doc.loc().y == doc.len_lines() {
                self.exe(Event::InsertLine(doc.loc().y, String::new()))?;
                let doc = self.try_doc().unwrap();
                if !doc.info.read_only {
                    self.highlighter().append("");
                }
            }
        }
        Ok(())
    }

    /// Ctrl+D includes selected rows and extra carets. Plugins default to the current row.
    pub fn delete_lines(&mut self, all: bool) -> Result<()> {
        let Some(doc) = self.try_doc() else { return Ok(()) };
        if doc.info.read_only {
            return Ok(());
        }
        let primary = doc.loc().y;
        let mut rows = std::collections::BTreeSet::from([primary]);
        if all {
            let anchor = doc.selection_anchor().y;
            rows.extend(primary.min(anchor)..=primary.max(anchor));
            rows.extend(doc.secondary_cursors.iter().map(|loc| loc.y));
        }
        let destination = primary - rows.range(..primary).count();
        // Work upwards so pending row numbers remain valid.
        for &y in rows.iter().rev() {
            let doc = self.try_doc().unwrap();
            if y < doc.len_lines() {
                let line = doc.read_line(y).unwrap().into_owned();
                self.exe(Event::DeleteLine(y, line))?;
                if rows.len() == 1 && y < self.highlighter().line_ref.len() {
                    self.highlighter().remove_line(y);
                }
            }
        }
        if rows.len() > 1 {
            self.try_doc_mut().unwrap().move_to(&Loc::at(0, destination));
            self.reload_highlight();
        }
        self.merge_cursors();
        Ok(())
    }

    /// Perform redo action
    pub fn redo(&mut self) -> Result<()> {
        if let Some(doc) = self.try_doc_mut() {
            doc.redo()?;
            self.reload_highlight();
        }
        Ok(())
    }

    /// Perform undo action
    pub fn undo(&mut self) -> Result<()> {
        if let Some(doc) = self.try_doc_mut() {
            doc.undo()?;
            self.reload_highlight();
        }
        Ok(())
    }

    /// Copy the selected text
    pub fn copy(&mut self) -> Result<bool> {
        if let Some(doc) = self.try_doc().filter(|doc| !doc.is_selection_empty()) {
            let selected_text = doc.selection_text();
            if selected_text.is_empty() {
                return Ok(false);
            }
            self.terminal.copy(&selected_text)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Cut the selected text
    pub fn cut(&mut self) -> Result<bool> {
        if let Some(doc) = self.try_doc() {
            doc.ensure_writable()?;
        }
        if self.copy()? {
            let playing = self.macro_man.playing;
            let doc = self.try_doc_mut().unwrap();
            if !playing {
                doc.commit();
            }
            doc.remove_selection();
            if !playing {
                doc.commit();
            }
            self.reload_highlight();
            return Ok(true);
        }
        Ok(false)
    }

    /// Shortcut to help rehighlight a line
    pub fn hl_edit(&mut self, y: usize) {
        if let Some(doc) = self.try_doc() {
            let line = doc.line(y).unwrap_or_default();
            self.highlighter().edit(y, &line);
        }
    }
}
