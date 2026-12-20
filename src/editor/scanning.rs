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

use super::{DocumentMouse, Editor};

struct Hit {
    path: PathBuf,
    start: Loc,
    end: Loc,
    preview: String,
}

// Apply the same exclusions to directory entries and open buffers.
fn excluded(path: &Path) -> bool {
    const SKIP: &[&str] = &[
        ".git", ".hg", ".svn", ".idea", ".vscode", ".vs", ".fleet", ".settings",
        ".project", ".classpath", "node_modules", "target", ".venv", "__pycache__",
    ];
    path.iter().any(|part| {
        let name = part.to_string_lossy();
        #[cfg(windows)]
        let name = name.to_ascii_lowercase();
        SKIP.contains(&name.as_ref()) || name.ends_with(".iml") || name.ends_with(".code-workspace")
    })
}

impl Editor {
    fn project_matches(&mut self, root: &Path, pattern: &regex::Regex, limit: usize) -> Result<(Vec<Hit>, usize)> {
        let mut skipped = 0;
        let mut dirs = vec![root.to_owned()];
        let mut files = BTreeMap::new();
        while let Some(dir) = dirs.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(err) if dir == root => return Err(OxError::FileOperation {
                    msg: format!("Reopen project folder {}: {err}", dir.display()),
                }),
                Err(_) => { skipped += 1; continue; }
            };
            for entry in entries {
                let Ok(entry) = entry else { skipped += 1; continue };
                if excluded(Path::new(&entry.file_name())) {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    skipped += 1;
                    continue;
                };
                if kind.is_file() {
                    files.insert(entry.path(), None);
                } else if kind.is_dir() {
                    dirs.push(entry.path());
                }
            }
        }

        // Sorted paths keep results stable. Open buffers override disk contents,
        // including new named files that haven't been saved yet.
        self.files.for_each_file_mut(&mut |file| {
            if let Some(name) = &file.doc.file_name {
                let path = PathBuf::from(name);
                if path.strip_prefix(root).is_ok_and(|p| !excluded(p)) {
                    if file.doc.info.lossy {
                        files.remove(&path);
                        skipped += 1;
                        return;
                    }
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
                    skipped += 1;
                    continue;
                };
                Box::new(BufReader::new(file))
            };
            let before = hits.len();
            let mut y = 0;
            for line in reader.lines() {
                let Some(line) = line.ok().filter(|s| !s.contains('\0')) else {
                    hits.truncate(before);
                    skipped += 1;
                    break;
                };
                // BufRead handles LF and CRLF. Include Ropey's other separators.
                for line in line.split(['\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}']) {
                    // Regex offsets are bytes, document positions count characters.
                    let (mut byte, mut x) = (0, 0);
                    for found in pattern.find_iter(line).take(limit - hits.len()) {
                        x += line[byte..found.start()].chars().count();
                        byte = found.start();
                        let from = line[..byte].char_indices().rev().nth(11).map_or(0, |(i, _)| i);
                        hits.push(Hit {
                            path: path.clone(),
                            start: Loc::at(x, y),
                            end: Loc::at(x + found.as_str().chars().count(), y),
                            preview: line[from..].chars().take(100).collect(),
                        });
                    }
                    y += 1;
                }
            }
            if hits.len() == limit { break; }
        }
        Ok((hits, skipped))
    }

    pub fn project_search(&mut self, lua: &Lua) -> Result<()> {
        const LIMIT: usize = 10_000;
        if self.try_doc().is_none() {
            return Ok(());
        }
        let root = PathBuf::from(self.project_root()?);
        let query = self.prompt("Search project")?;
        if query.is_empty() {
            return Ok(());
        }
        let pattern = regex::Regex::new(&query).map_err(|err| OxError::FileOperation {
            msg: err.to_string().lines().last().unwrap_or("Invalid pattern").into(),
        })?;
        let (mut hits, skipped) = self.project_matches(&root, &pattern, LIMIT + 1)?;
        let coverage = if skipped == 0 { String::new() } else { format!(" ({skipped} skipped)") };
        if hits.is_empty() {
            self.feedback = Feedback::Info(format!("No matches in project{coverage}"));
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
            let name = if name.as_os_str().len() > size()?.w / 3 {
                name.file_name().map(Path::new).unwrap_or(name)
            } else { name };
            let label = format!(
                "[{}/{total}]{coverage} {}:{}:{}  {}",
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
                    let name = hit.path.to_string_lossy();
                    if let Some((pane, tab)) = self.files.find_document(&name) {
                        self.ptr = pane.clone();
                        self.files.move_to(pane, tab);
                    } else {
                        let file = self.open_fc(&name, false)?;
                        let valid = file.doc.read_line(hit.start.y).is_some_and(|line| {
                            let byte = Searcher::char_to_raw(hit.start.x, &line);
                            line[..byte].chars().count() == hit.start.x && pattern.find_at(&line, byte).is_some_and(|m| {
                                m.start() == byte && m.as_str().chars().count() == hit.end.x - hit.start.x
                            })
                        });
                        if !valid {
                            return Err(OxError::FileOperation { msg: "Result changed. Search again.".into() });
                        }
                        self.insert_file(file);
                        self.next();
                    }
                    self.update_cwd();
                    self.splits.focus_editor();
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
        let mut found = false;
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
                            found = self.initial_match(&target).is_some();
                        }
                    }
                    // Add to the input string if the user presses a character
                    (KMod::NONE | KMod::SHIFT, KCode::Char(c)) => {
                        target.push(c);
                        self.try_doc_mut().unwrap().move_to(&cache);
                        found = self.initial_match(&target).is_some();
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

        if !found {
            let doc = self.try_doc_mut().unwrap();
            doc.move_to(&cache);
            doc.cursor.selection_end = selection;
            self.feedback = Feedback::Info("No matches".into());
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
                    (KMod::NONE, KCode::Left) => {
                        if self.prev_match(&target).is_none() {
                            self.try_doc_mut().unwrap().move_bottom();
                            self.prev_match(&target);
                        }
                    }
                    // On right key, move to the next match in the document
                    (KMod::NONE, KCode::Right) => {
                        if self.next_match(&target, 1).is_none() {
                            self.try_doc_mut().unwrap().move_top();
                            self.next_match(&target, 0);
                        }
                    }
                    _ => (),
                }
            }
            self.update_highlighter();
        }
        self.try_doc_mut().unwrap().cancel_selection();
        Ok(())
    }

    /// Prefer a match containing the caret before looking ahead or behind it.
    fn initial_match(&mut self, target: &str) -> Option<String> {
        if target.is_empty() {
            return None;
        }
        let doc = self.try_doc_mut()?;
        let cursor = doc.char_loc();
        if cursor.x > 0 && let Some(line) = doc.read_line(cursor.y) {
            let byte = Searcher::char_to_raw(cursor.x, &line);
            let re = regex::Regex::new(target).ok()?;
            if let Some(hit) = re.find_iter(&line).find(|m| m.start() < byte && byte < m.end()) {
                let x = Searcher::raw_to_char(hit.start(), &line);
                doc.move_to(&Loc::at(x, cursor.y));
            }
        }
        self.next_match(target, 0).or_else(|| self.prev_match(target))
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
        let Some(doc) = self.try_doc() else { return Ok(()) };
        let position = DocumentMouse::capture(doc);
        let (offset, column) = (doc.offset, doc.old_cursor);
        let result = self.replace_menu(lua, &position);
        if let Some(doc) = self.try_doc_mut() {
            position.apply(doc);
            doc.old_cursor = column;
            doc.offset = offset;
            doc.bring_cursor_in_viewport();
        }
        result
    }

    fn replace_menu(&mut self, lua: &Lua, position: &DocumentMouse) -> Result<()> {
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
        let mut mtch = self.initial_match(&target);
        if mtch.is_none() {
            self.feedback = Feedback::Info("No matches".into());
            return Ok(());
        }
        let mut skip = 0;
        // Enter into the replace menu
        while !done {
            // Rerender
            self.needs_rerender = true;
            self.render(lua)?;
            // Write custom status line for the replace mode
            self.terminal.prepare_line(h);
            let hint = if mtch.is_some() {
                "[<-] Previous | [->] Next | [Enter] Replace | [Tab] Replace All | [Esc] Exit"
            } else {
                "[Enter] Replace next | [<-] Previous | [->] Next | [Esc] Exit"
            };
            display!(self, editor_bg, Print(hint), Print(" ".repeat(w.saturating_sub(hint.len()))));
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
                    (KMod::NONE, KCode::Esc) => done = true,
                    (KMod::NONE, KCode::Left) => {
                        if let Some(previous) = self.prev_match(&target) {
                            mtch = Some(previous);
                        }
                    }
                    (KMod::NONE, KCode::Right) => {
                        let advance = if mtch.is_some() { 1 } else { skip };
                        if let Some(next) = self.next_match(&target, advance) {
                            mtch = Some(next);
                        }
                    }
                    (KMod::NONE, KCode::Enter) => {
                        if let Some(text) = mtch.take().or_else(|| self.next_match(&target, skip)) {
                            self.do_replace(&target, &into, &text, position)?;
                            // A zero-width match consumed no original character.
                            skip = usize::from(text.is_empty());
                        } else {
                            self.feedback = Feedback::Info("No more matches".into());
                        }
                    }
                    (KMod::NONE, KCode::Tab) => {
                        self.try_doc().unwrap().ensure_writable()?;
                        self.do_replace_all(&target, &into, position);
                        mtch = None;
                    }
                    _ => (),
                }
            }
            // Update syntax highlighter if necessary
            self.update_highlighter();
        }
        Ok(())
    }

    /// Replace an instance in a document
    fn do_replace(&mut self, target: &str, into: &str, text: &str, position: &DocumentMouse) -> Result<()> {
        if let Some(doc) = self.try_doc_mut() {
            let loc = doc.char_loc();
            if loc != doc.selection_loc_bound().0 || doc.selection_text() != text {
                return Ok(());
            }
            let line = doc.read_line(loc.y).ok_or(kaolinite::event::Error::OutOfRange)?;
            let byte = Searcher::char_to_raw(loc.x, &line);
            let re = regex::Regex::new(target).map_err(std::io::Error::other)?;
            let Some(caps) = re.captures_at(&line, byte) else { return Ok(()) };
            let mut replacement = String::new();
            caps.expand(into, &mut replacement);
            position.clone().apply(doc);
            doc.commit();
            doc.replace(loc, text, &replacement)?;
            Self::commit_replacement(doc, position);
            // Update syntax highlighter
            self.update_highlighter();
            if let Some(file) = self.files.get_mut(self.ptr.clone()) {
                file.highlighter.edit(loc.y, &file.doc.lines[loc.y]);
            }
        }
        Ok(())
    }

    /// Replace all instances in a document
    fn do_replace_all(&mut self, target: &str, into: &str, position: &DocumentMouse) {
        if let Some(doc) = self.try_doc_mut() {
            position.clone().apply(doc);
            doc.replace_all(target, into);
            Self::commit_replacement(doc, position);
            self.reload_highlight();
        }
    }

    // Keep the search position for navigation, but never store it in history.
    fn commit_replacement(doc: &mut kaolinite::Document, position: &DocumentMouse) {
        let resume = doc.char_loc();
        position.clone().apply(doc);
        doc.commit();
        doc.move_to(&resume);
    }
}
