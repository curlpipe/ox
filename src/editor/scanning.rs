/// Functions for searching and replacing
use crate::error::{OxError, Result};
use crate::events::wait_for_event_hog;
use crate::ui::{Feedback, key_event, size};
use crate::{config, display};
use crossterm::{
    event::{KeyCode as KCode, KeyModifiers as KMod},
    style::{Attribute, Print, SetAttribute, SetBackgroundColor as Bg},
};
use kaolinite::searching::Searcher;
use kaolinite::utils::{Loc, Size};
use mlua::Lua;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};

use super::{Editor, FileLayout};

struct Hit {
    path: PathBuf,
    start: Loc,
    end: Loc,
    preview: String,
}

impl Editor {
    fn project_matches(&mut self, root: &Path, pattern: &regex::Regex, limit: usize) -> Vec<Hit> {
        // Don't descend through symlinks or scan generated dependency and VCS trees.
        const SKIP: &[&str] = &[".git", ".hg", ".svn", "node_modules", "target", ".venv", "__pycache__"];
        let mut dirs = vec![root.to_owned()];
        let mut files = BTreeMap::new();
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_file() {
                    files.insert(entry.path(), None);
                } else if kind.is_dir() && !SKIP.contains(&entry.file_name().to_string_lossy().as_ref()) {
                    dirs.push(entry.path());
                }
            }
        }

        // Sorted paths keep results stable. Open buffers override disk contents,
        // including new named files that haven't been saved yet.
        self.files.for_each_file_mut(&mut |file| {
            if let Some(name) = &file.doc.file_name {
                let path = PathBuf::from(name);
                if path.starts_with(root) {
                    files.insert(path, Some(file.doc.file.clone()));
                }
            }
        });
        let mut hits = Vec::new();
        for (path, buffer) in files {
            let reader: Box<dyn BufRead> = if let Some(buffer) = buffer {
                Box::new(Cursor::new(buffer.to_string()))
            } else {
                let Ok(file) = std::fs::File::open(&path) else {
                    continue;
                };
                Box::new(BufReader::new(file))
            };
            for (y, line) in reader.lines().enumerate() {
                let Ok(line) = line else { break };
                if line.contains('\0') {
                    break;
                }
                // Regex offsets are bytes, document positions count characters.
                let (mut byte, mut x) = (0, 0);
                for found in pattern.find_iter(&line) {
                    x += line[byte..found.start()].chars().count();
                    byte = found.start();
                    hits.push(Hit {
                        path: path.clone(),
                        start: Loc::at(x, y),
                        end: Loc::at(x + found.as_str().chars().count(), y),
                        preview: line.trim().chars().take(100).collect(),
                    });
                    if hits.len() == limit {
                        return hits;
                    }
                }
            }
        }
        hits
    }

    pub fn project_search(&mut self, lua: &Lua) -> Result<()> {
        const LIMIT: usize = 10_000;
        if self.try_doc().is_none()
            && !matches!(self.files.get_raw(&self.ptr), Some(FileLayout::FileTree))
        {
            return Ok(());
        }
        let root = PathBuf::from(self.project_root()?);
        let query = self.prompt("Search project")?;
        if query.is_empty() {
            return Ok(());
        }
        let pattern = regex::Regex::new(&query).map_err(std::io::Error::other)?;
        let mut hits = self.project_matches(&root, &pattern, LIMIT + 1);
        if hits.is_empty() {
            self.feedback = Feedback::Info("No matches in project".into());
            return Ok(());
        }
        let total = if hits.len() > LIMIT {
            hits.truncate(LIMIT);
            format!("{LIMIT}+")
        } else {
            hits.len().to_string()
        };
        let mut index = 0;
        loop {
            let hit: &Hit = &hits[index];
            let name = hit.path.strip_prefix(&root).unwrap_or(&hit.path);
            let label = format!(
                "[{}/{total}] {}:{}:{}  {}",
                index + 1,
                name.display(),
                hit.start.y + 1,
                hit.start.x + 1,
                hit.preview
            );
            self.feedback = Feedback::Info(label.replace(char::is_control, " "));
            self.needs_rerender = true;
            self.render(lua)?;
            match key_event(&wait_for_event_hog(self), &mut self.macro_man) {
                Some((_, KCode::Esc)) => return Err(OxError::Cancelled),
                Some((_, KCode::Up | KCode::Left)) => index = (index + hits.len() - 1) % hits.len(),
                Some((_, KCode::Down | KCode::Right)) => index = (index + 1) % hits.len(),
                Some((_, KCode::Enter)) => {
                    self.focus_file(&hit.path.to_string_lossy())?;
                    if let Some(doc) = self.try_doc_mut() {
                        doc.move_to(&hit.end);
                        doc.select_to(&hit.start);
                    }
                    return Ok(());
                }
                _ => (),
            }
        }
    }

    /// Use search feature
    pub fn search(&mut self, lua: &Lua) -> Result<()> {
        // Block any non-documents from activating search
        if self.try_doc().is_none() {
            return Ok(());
        }
        // Gather data
        let editor_bg = Bg(config!(self.config, colors).editor_bg.to_color()?);
        let cache = self.try_doc().unwrap().char_loc();
        let selection = self.try_doc().unwrap().cursor.selection_end;
        // Prompt for a search term
        let mut target = String::new();
        let mut done = false;
        while !done {
            let Size { w, h } = size()?;
            // Rerender the editor
            self.needs_rerender = true;
            self.render(lua)?;
            // Render prompt message
            self.terminal.prepare_line(h);
            display!(
                self,
                editor_bg,
                "Search: ",
                target.clone(),
                "│",
                " ".to_string().repeat(w)
            );
            // Move back to correct cursor position
            if let Some(Loc { x, y }) = self.cursor_position() {
                self.terminal.goto(x, y);
                self.terminal.show_cursor();
            } else {
                self.terminal.hide_cursor();
            }
            self.terminal.flush()?;
            if let Some((modifiers, code)) =
                key_event(&wait_for_event_hog(self), &mut self.macro_man)
            {
                match (modifiers, code) {
                    // Exit the menu when the enter key is pressed
                    (KMod::NONE, KCode::Enter) => done = true,
                    // Cancel operation
                    (KMod::NONE, KCode::Esc) => {
                        if let Some(doc) = self.try_doc_mut() {
                            doc.move_to(&cache);
                            doc.cursor.selection_end = selection;
                        }
                        return Err(OxError::Cancelled);
                    }
                    // Remove from the input string if the user presses backspace
                    (KMod::NONE, KCode::Backspace) => {
                        if target.pop().is_some() {
                            self.try_doc_mut().unwrap().move_to(&cache);
                            self.next_match(&target, 0);
                        }
                    }
                    // Add to the input string if the user presses a character
                    (KMod::NONE | KMod::SHIFT, KCode::Char(c)) => {
                        target.push(c);
                        self.try_doc_mut().unwrap().move_to(&cache);
                        self.next_match(&target, 0);
                    }
                    _ => (),
                }
            }
        }

        // If no target is given, do nothing
        if target.is_empty() {
            if let Some(doc) = self.try_doc_mut() {
                doc.move_to(&cache);
                doc.cursor.selection_end = selection;
            }
            return Ok(());
        }
        if let Err(err) = synoptic::Regex::new(&target) {
            if let Some(doc) = self.try_doc_mut() {
                doc.move_to(&cache);
                doc.cursor.selection_end = selection;
            }
            let message = err.to_string();
            self.feedback = crate::ui::Feedback::Error(
                message.lines().last().unwrap_or("Invalid search pattern").to_owned(),
            );
            return Ok(());
        }

        // Main body of the search feature
        let mut done = false;
        let Size { w, h } = size()?;
        // Enter into search menu
        while !done {
            // Rerender the editor
            self.needs_rerender = true;
            self.render(lua)?;
            // Render custom status line with mode information
            self.terminal.prepare_line(h);
            display!(
                self,
                editor_bg,
                Print("[<-]: Search previous | [->]: Search next | [Enter] Finish | [Esc] Cancel"),
                Print(" ".repeat(w.saturating_sub(73)))
            );
            // Move back to correct cursor position
            if let Some(Loc { x, y }) = self.cursor_position() {
                self.terminal.goto(x, y);
                self.terminal.show_cursor();
            } else {
                self.terminal.hide_cursor();
            }
            self.terminal.flush()?;
            // Handle events
            if let Some((modifiers, code)) =
                key_event(&wait_for_event_hog(self), &mut self.macro_man)
            {
                match (modifiers, code) {
                    // On return or escape key, exit menu
                    (KMod::NONE, KCode::Enter) => done = true,
                    (KMod::NONE, KCode::Esc) => {
                        if let Some(doc) = self.try_doc_mut() {
                            doc.move_to(&cache);
                            doc.cursor.selection_end = selection;
                        }
                        return Ok(());
                    }
                    // On left key, move to the previous match in the document
                    (KMod::NONE, KCode::Left) => std::mem::drop(self.prev_match(&target)),
                    // On right key, move to the next match in the document
                    (KMod::NONE, KCode::Right) => std::mem::drop(self.next_match(&target, 1)),
                    _ => (),
                }
            }
            self.update_highlighter();
        }
        self.try_doc_mut().unwrap().cancel_selection();
        Ok(())
    }

    /// Move to the next match, starting `skip` characters after the cursor.
    pub fn next_match(&mut self, target: &str, skip: usize) -> Option<String> {
        if target.is_empty() {
            return None;
        }

        if let Some(doc) = self.try_doc_mut() {
            let mtch = doc.next_match(target, skip)?;
            // Select match
            doc.cancel_selection();
            let mut move_to = mtch.loc;
            move_to.x += mtch.text.chars().count();
            doc.move_to(&move_to);
            doc.select_to(&mtch.loc);
            // Update highlighting
            self.update_highlighter();
            Some(mtch.text)
        } else {
            None
        }
    }

    /// Move to the previous match
    pub fn prev_match(&mut self, target: &str) -> Option<String> {
        if target.is_empty() {
            return None;
        }

        if let Some(doc) = self.try_doc_mut() {
            let mtch = doc.prev_match(target)?;
            doc.move_to(&mtch.loc);
            // Select match
            doc.cancel_selection();
            let mut move_to = mtch.loc;
            move_to.x += mtch.text.chars().count();
            doc.move_to(&move_to);
            doc.select_to(&mtch.loc);
            // Update highlighting
            self.update_highlighter();
            Some(mtch.text)
        } else {
            None
        }
    }

    /// Use replace feature
    pub fn replace(&mut self, lua: &Lua) -> Result<()> {
        // Block any non-documents from activating replace
        if self.try_doc().is_none() {
            return Ok(());
        }
        // Gather data
        let editor_bg = Bg(config!(self.config, colors).editor_bg.to_color()?);
        // Request replace information
        let target = self.prompt("Replace")?;
        // If no target is given, do nothing
        if target.is_empty() {
            return Ok(());
        }
        if let Err(err) = synoptic::Regex::new(&target) {
            let message = err.to_string();
            self.feedback = crate::ui::Feedback::Error(
                message.lines().last().unwrap_or("Invalid replace pattern").to_owned(),
            );
            return Ok(());
        }
        let into = self.prompt("With")?;
        let mut done = false;
        let Size { w, h } = size()?;
        // Check for a match spanning the cursor before searching either side of it.
        let doc = self.try_doc_mut().unwrap();
        let cursor = doc.char_loc();
        let mut spanning = None;
        if cursor.x > 0 {
            if let Some(line) = doc.read_line(cursor.y) {
                spanning = Searcher::new(&target)
                    .with_capture_fallback()
                    .lfinds(&line)
                    .into_iter()
                    .find(|found| {
                        found.loc.x < cursor.x
                            && cursor.x < found.loc.x + found.text.chars().count()
                    });
            }
        }
        let mut mtch = if let Some(found) = spanning {
            doc.move_to(&Loc::at(found.loc.x + found.text.chars().count(), cursor.y));
            doc.select_to(&Loc::at(found.loc.x, cursor.y));
            Some(found.text)
        } else {
            self.next_match(&target, 0)
                .or_else(|| self.prev_match(&target))
        };
        if mtch.is_none() {
            return Ok(());
        }
        self.update_highlighter();
        // Enter into the replace menu
        while !done {
            // Rerender
            self.needs_rerender = true;
            self.render(lua)?;
            // Write custom status line for the replace mode
            self.terminal.prepare_line(h);
            display!(
                self,
                editor_bg,
                Print(
                    "[<-] Previous | [->] Next | [Enter] Replace | [Tab] Replace All | [Esc] Exit"
                ),
                Print(" ".repeat(w.saturating_sub(76)))
            );
            // Move back to correct cursor location
            if let Some(Loc { x, y }) = self.cursor_position() {
                self.terminal.goto(x, y);
                self.terminal.show_cursor();
            } else {
                self.terminal.hide_cursor();
            }
            self.terminal.flush()?;
            // Handle events
            if let Some((modifiers, code)) =
                key_event(&wait_for_event_hog(self), &mut self.macro_man)
            {
                match (modifiers, code) {
                    // On escape key, exit
                    (KMod::NONE, KCode::Esc) => done = true,
                    // On left key, move to the next match, keeping note of what that match is
                    (KMod::NONE, KCode::Left) => {
                        if let Some(previous) = self.prev_match(&target) {
                            mtch = Some(previous);
                        }
                    }
                    // On right key, move to the previous match, keeping note of what that match is
                    (KMod::NONE, KCode::Right) => {
                        if let Some(next) = self.next_match(&target, 1) {
                            mtch = Some(next);
                        }
                    }
                    // On return key, perform replacement
                    (KMod::NONE, KCode::Enter) => {
                        if let Some(text) = mtch.take() {
                            self.do_replace(&into, &text)?;
                        }
                    }
                    // On tab key, replace all instances within the document
                    (KMod::NONE, KCode::Tab) => {
                        self.do_replace_all(&target, &into);
                        mtch = None;
                    }
                    _ => (),
                }
            }
            // Update syntax highlighter if necessary
            self.update_highlighter();
        }
        self.try_doc_mut().unwrap().cancel_selection();
        Ok(())
    }

    /// Replace an instance in a document
    fn do_replace(&mut self, into: &str, text: &str) -> Result<()> {
        if let Some(doc) = self.try_doc_mut() {
            let loc = doc.char_loc();
            if loc != doc.selection_loc_bound().0 || doc.selection_text() != text {
                return Ok(());
            }
            // Commit events to event manager (for undo / redo)
            doc.commit();
            // Do the replacement
            doc.replace(loc, text, into)?;
            doc.move_to(&loc);
            // Update syntax highlighter
            self.update_highlighter();
            if let Some(file) = self.files.get_mut(self.ptr.clone()) {
                file.highlighter.edit(loc.y, &file.doc.lines[loc.y]);
            }
        }
        Ok(())
    }

    /// Replace all instances in a document
    fn do_replace_all(&mut self, target: &str, into: &str) {
        if let Some(doc) = self.try_doc_mut() {
            doc.replace_all(target, into);
            self.reload_highlight();
        }
    }
}
