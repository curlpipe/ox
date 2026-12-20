//! Opening, saving and changing files, including the project and open tabs.
use super::{Editor, FileContainer, FileLayout};
use crate::config;
use crate::config::Config;
use crate::error::{OxError, Result};
use crate::ui::{Feedback, size};
use kaolinite::Document;
use kaolinite::event::Error as KError;
use kaolinite::utils::{canonical_path_name, get_absolute_path, get_file_name};
use std::{env, fs, io, io::ErrorKind, path::Path};
use synoptic::Highlighter;

// Canonicalize the parent too when the final component does not exist yet.
fn document_path(name: &str) -> io::Result<String> {
    let path = std::path::absolute(name)?;
    let normalized = path.canonicalize().unwrap_or_else(|_| {
        match (path.parent().and_then(|p| p.canonicalize().ok()), path.file_name()) {
            (Some(parent), Some(base)) => parent.join(base),
            _ => path,
        }
    });
    Ok(canonical_path_name(&normalized))
}

fn detect_root(dir: &Path) -> &Path {
    // Prefer the nearest repository or build manifest, including nested packages.
    let markers = [
        ".git",
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "CMakeLists.txt",
        "Makefile",
    ];
    if let Some(root) = dir
        .ancestors()
        .find(|p| p.join(".git").is_dir() || markers.iter().any(|m| p.join(m).is_file()))
    {
        return root;
    }
    let common = [
        "src", "lib", "bin", "build", "dist", "tests", "test", "include", "out", "target",
    ];
    dir.ancestors()
        .find(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| !common.contains(&s))
        })
        .unwrap_or(dir)
}

impl FileContainer {
    // A new path can change the language on create, Save As or rename.
    fn set_path(&mut self, path: String, config: &Config) {
        self.doc.file_name = Some(path);
        let document = config!(config, document);
        self.doc.set_tab_width(document.tab_width);
        self.explicit_type = false;
        self.file_type = document.file_types.identify(&mut self.doc);
        self.reset_highlighter(config);
    }

    fn save(&mut self, config: &Config) -> kaolinite::event::Result<()> {
        self.doc.save()?;
        if !self.explicit_type {
            let kind = config!(config, document).file_types.identify(&mut self.doc);
            if kind.as_ref().map(|t| &t.name) != self.file_type.as_ref().map(|t| &t.name) {
                self.file_type = kind;
                self.reset_highlighter(config);
            }
        }
        Ok(())
    }

    pub fn reset_highlighter(&mut self, config: &Config) {
        let width = self.doc.tab_width;
        self.highlighter = self.file_type.as_ref().map_or_else(
            || Highlighter::new(width),
            |kind| kind.get_highlighter(config, width),
        );
        self.highlighter.run(&self.doc.lines);
    }
}

impl Editor {
    /// The first named document sets the root until the user chooses another folder.
    fn detect_project(&mut self, file: &str) {
        if self.project_root.is_none() {
            self.project_root = Path::new(file)
                .parent()
                .map(|dir| detect_root(dir).to_string_lossy().into_owned());
        }
    }

    pub fn project_root(&self) -> Result<String> {
        self.project_root
            .clone()
            .or_else(kaolinite::utils::get_cwd)
            .ok_or(OxError::InvalidPath)
    }

    /// Explicit folder selection takes precedence over automatic detection.
    pub fn open_project(&mut self, folder: &str) -> Result<()> {
        if !Path::new(folder).is_dir() {
            return Err(OxError::InvalidPath);
        }
        self.project_root = Some(get_absolute_path(folder).ok_or(OxError::InvalidPath)?);
        self.explicit_project = true;
        self.greet = false;
        Ok(())
    }

    /// Use the selected folder until a file inside it supplies a working directory.
    pub fn project_base(&self) -> Option<&Path> {
        let root = Path::new(self.project_root.as_deref()?);
        let current = self.try_doc().and_then(|doc| doc.file_name.as_deref());
        (self.explicit_project && !current.is_some_and(|p| Path::new(p).starts_with(root)))
            .then_some(root)
    }

    /// Function to open a document into the editor
    pub fn open(&mut self, file_name: &str) -> Result<()> {
        let file = self.open_fc(file_name, true)?;
        self.insert_file(file);
        Ok(())
    }

    pub fn insert_file(&mut self, file: FileContainer) {
        if let Some((files, ptr)) = self.files.get_atom_mut(&self.ptr) {
            // Atom already exists
            files.insert((*ptr + 1).min(files.len()), file);
        } else {
            // Atom ought to be created
            self.files = FileLayout::Atom(vec![file], 0);
        }
    }

    /// Function to create a file container
    pub fn open_fc(&mut self, file_name: &str, focus_existing: bool) -> Result<FileContainer> {
        let path = document_path(file_name)?;
        if let Some((idx, ptr)) = self.files.find_document(&path) {
            let file = get_file_name(file_name).unwrap_or_default();
            if !focus_existing {
                return Err(OxError::AlreadyOpen { file });
            }
            // Move to existing file
            self.ptr.clone_from(&idx);
            self.files.move_to(idx, ptr);
            if let Some(doc) = self.try_doc() {
                doc.check_disk().map_err(|err| OxError::FileOperation {
                    msg: format!("Buffer kept. Close and reopen to reload. {err}"),
                })?;
            }
            // Send out error message
            return Err(OxError::AlreadyOpen { file });
        }
        let metadata = fs::metadata(file_name).map_err(KError::Io)?;
        if !metadata.is_file() {
            return Err(KError::Io(io::Error::new(ErrorKind::IsADirectory, "Expected a regular file")).into());
        }
        let mut size = size()?;
        size.h = size.h.saturating_sub(1 + self.push_down);
        let mut doc = Document::open(size, file_name)?;
        if let Some(path) = &doc.file_name {
            self.detect_project(path);
        }
        // Collect various data from the document
        let tab_width = config!(self.config, document).tab_width;
        doc.set_tab_width(tab_width);
        doc.load_to(size.h);
        let file_type = config!(self.config, document).file_types.identify(&mut doc);
        // Update in the syntax highlighter
        let mut highlighter = file_type.as_ref().map_or_else(
            || Highlighter::new(tab_width),
            |t| t.get_highlighter(&self.config, tab_width),
        );
        highlighter.run(&doc.lines);
        // Add in the file
        let file = FileContainer {
            doc,
            highlighter,
            file_type,
            explicit_type: false,
        };
        Ok(file)
    }

    // Both tree clicks and search results should reuse an existing tab.
    pub fn focus_file(&mut self, name: &str) -> Result<()> {
        // A plugin can open a file while a terminal has focus. Keep the
        // terminal and its neighbours intact by targeting a document pane.
        if self.files.get_atom(&self.ptr).is_none() && self.files.len() != 0 {
            let Some((path, _)) = self
                .render_cache
                .span
                .iter()
                .find(|(path, _)| self.files.get_atom(path).is_some())
            else {
                return Err(OxError::InvalidPath);
            };
            self.ptr.clone_from(path);
        }
        match self.open(name) {
            Ok(()) => self.next(),
            Err(OxError::AlreadyOpen { .. }) => (),
            Err(err) => return Err(err),
        }
        self.update_cwd();
        Ok(())
    }

    /// Function to try opening a document, and if it doesn't exist, create it
    pub fn open_or_new(&mut self, file_name: String) -> Result<()> {
        match self.open(&file_name) {
            Err(OxError::Kaolinite(KError::Io(err)))
                if err.kind() == ErrorKind::NotFound => {}
            result => return result,
        }
        let path = document_path(&file_name)?;
        self.blank()?;
        self.detect_project(&path);
        if let Some((files, ptr)) = self.files.get_atom_mut(&self.ptr) {
            let index = (*ptr + 1).min(files.len() - 1);
            let file = &mut files[index];
            file.set_path(path, &self.config);
            file.doc.event_mgmt.force_not_with_disk = true;
        }
        Ok(())
    }

    /// Save the document to disk.
    pub fn save(&mut self) -> Result<()> {
        if let Some(file) = self.files.get_mut(&self.ptr) {
            let doc = &file.doc;
            if doc.file_name.is_none() && !doc.info.read_only {
                return self.save_as();
            }
            if doc.is_saved() && !doc.info.lossy {
                self.feedback = Feedback::Info("No changes to save".into());
                return Ok(());
            }
            // Perform the save
            file.save(&self.config)?;
            // All done
            self.feedback = Feedback::Info("Document saved successfully".to_string());
        }
        Ok(())
    }

    /// save the document to the disk at a specified path
    pub fn save_as(&mut self) -> Result<()> {
        if self.try_doc().is_some() {
            let mut file_name = self.prompt("Save as")?;
            while file_name.is_empty() {
                file_name = self.prompt("Filename required. Save as")?;
            }
            let destination = self.project_base().unwrap_or(Path::new("")).join(&file_name);
            let path = document_path(&destination.to_string_lossy())?;
            let same = self.try_doc().unwrap().file_name.as_deref() == Some(&path);
            if !same && self.files.find_document(&path).is_some() {
                return Err(OxError::AlreadyOpen { file: file_name });
            }
            let doc = self.try_doc().unwrap();
            let copy = doc.save_copy(&path)?;
            let switch = if same || doc.file_name.is_none() {
                true
            } else {
                match self.prompt("File saved. Continue editing the new file? [y/N]") {
                    Ok(answer) => {
                        answer.trim().eq_ignore_ascii_case("y")
                            || answer.trim().eq_ignore_ascii_case("yes")
                    }
                    Err(OxError::Cancelled) => false,
                    Err(err) => return Err(err),
                }
            };
            if switch {
                self.try_doc_mut().unwrap().adopt_copy(copy).map_err(|err| {
                    let reason = match err {
                        KError::Io(e) if e.kind() == ErrorKind::NotFound => "disappeared".into(),
                        KError::ChangedOnDisk => "changed on disk".into(),
                        other => other.to_string(),
                    };
                    OxError::FileOperation { msg: format!("{file_name} {reason}. Retry Save As.") }
                })?;
                self.detect_project(&path);
                if let Some(file) = self.files.get_mut(&self.ptr) {
                    file.set_path(path, &self.config);
                }
                self.update_cwd();
            }
            // Commit events to event manager (for undo / redo)
            self.try_doc_mut().unwrap().commit();
            // All done
            self.feedback = Feedback::Info(format!("Document saved as {file_name} successfully"));
        }
        Ok(())
    }

    /// Save all the open documents to the disk
    pub fn save_all(&mut self) -> Result<()> {
        let mut saved = 0;
        let mut failures = Vec::new();
        self.files.for_each_file_mut(&mut |file| {
            if file.doc.is_saved() {
                return;
            }
            match file.save(&self.config) {
                Ok(()) => saved += 1,
                Err(err) => {
                    let name = file.doc.file_name.as_deref().and_then(get_file_name).unwrap_or_else(|| "[unnamed]".into());
                    let reason = match err {
                        KError::NoFileName => "use Save As".into(),
                        KError::ReadOnlyFile => "read only".into(),
                        KError::ChangedOnDisk => "changed on disk".into(),
                        other => other.to_string(),
                    };
                    failures.push(format!("{name} ({reason})"));
                }
            }
        });
        if !failures.is_empty() {
            return Err(OxError::FileOperation {
                msg: format!("Saved {saved}, failed {}: {}", failures.len(), failures.join(", ")),
            });
        }
        self.feedback = Feedback::Info(if saved == 0 {
            "No changes to save".into()
        } else {
            format!("Saved {saved} document(s)")
        });
        Ok(())
    }

    /// Updates the current working directory of the editor
    pub fn update_cwd(&self) {
        if let Some(name) = self.try_doc().and_then(|doc| doc.file_name.as_deref())
            && let Some(cwd) = Path::new(name).parent()
        {
            let _ = env::set_current_dir(cwd);
        }
    }

    pub fn check_destination(&self, path: &str) -> io::Result<()> {
        if self.files.find_document(&document_path(path)?).is_some() {
            return Err(io::Error::new(ErrorKind::AlreadyExists, "Destination already open"));
        }
        Ok(())
    }

    pub fn create_path(path: &str) -> io::Result<()> {
        if path.ends_with(std::path::is_separator) {
            fs::create_dir_all(path)
        } else {
            fs::File::create_new(path).map(drop)
        }
    }

    /// Finish writing plugin data before replacing an existing file. Never
    /// reuse a leftover temporary file or replace a configuration symlink.
    pub fn write_file(path: &str, data: &[u8]) -> io::Result<()> {
        use io::Write;
        let target = Path::new(path);
        let target = if target.is_symlink() {
            target.canonicalize()?
        } else {
            target.to_owned()
        };
        let mut tmp = target.as_os_str().to_owned();
        tmp.push(".new");
        let mut file = fs::File::create_new(&tmp)?;
        let write = || -> io::Result<()> {
            if let Ok(meta) = target.metadata() {
                file.set_permissions(meta.permissions())?;
            }
            file.write_all(data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, target)
        };
        let result = write();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub fn copy_file(source: &str, path: &str) -> io::Result<()> {
        let mut source = fs::File::open(source)?;
        let permissions = source.metadata()?.permissions();
        let mut dest = fs::File::create_new(path)?;
        let result =
            io::copy(&mut source, &mut dest).and_then(|_| dest.set_permissions(permissions));
        if result.is_err() {
            drop(dest);
            let _ = fs::remove_file(path);
        }
        result
    }

    pub fn delete_file(&mut self, name: &str) -> Result<bool> {
        if !Path::new(name).is_file() {
            return Err(io::Error::other("Folders can't be deleted in Ox: too dangerous").into());
        }
        let path = get_absolute_path(name).unwrap_or_else(|| name.to_owned());
        let original = same_file::Handle::from_path(name)?;
        let file = get_file_name(name).unwrap_or_default();
        let warning = if self.files.find(&path).is_some() { " and discard edits" } else { "" };
        let room = size()?.w.saturating_sub(warning.len() + 21);
        let file = kaolinite::utils::trim(&file, 0, room, 4);
        let question = format!("Delete {file}{warning}? [y/N]");
        let answer = self.prompt(question)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Ok(false);
        }
        if original != same_file::Handle::from_path(name)? {
            return Err(io::Error::other("File changed during confirmation. Delete cancelled").into());
        }
        fs::remove_file(name)?;
        while let Some((pane, index)) = self.files.find(&path) {
            if let Some((tabs, selected)) = self.files.get_atom_mut(pane) {
                tabs.remove(index);
                *selected = if *selected > index {
                    *selected - 1
                } else {
                    (*selected).min(tabs.len().saturating_sub(1))
                };
            }
        }
        self.new_if_empty()?;
        Ok(true)
    }

    pub fn move_path(&mut self, old_file: &str, path: &str) -> Result<()> {
        let old = get_absolute_path(old_file).unwrap_or_else(|| old_file.to_owned());
        let case_change = cfg!(windows) && old_file != path && old_file.eq_ignore_ascii_case(path)
            && get_absolute_path(path).as_deref() == Some(old.as_str());
        // On Unix rename can silently replace an existing destination.
        if !case_change {
            if Path::new(path).symlink_metadata().is_ok() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "Destination exists").into());
            }
            self.check_destination(path)?;
        }
        // Windows locks ancestors of the process working directory.
        let target = std::path::absolute(path)?;
        let cwd = env::current_dir()?;
        if cfg!(windows) && cwd.starts_with(&old) {
            let source = std::path::absolute(old_file)?;
            env::set_current_dir(source.parent().ok_or(OxError::InvalidPath)?)?;
            if let Err(err) = fs::rename(&source, &target) {
                env::set_current_dir(cwd)?;
                return Err(err.into());
            }
        } else {
            fs::rename(old_file, &target)?;
        }
        let path = canonical_path_name(&target.canonicalize().unwrap_or(target));
        if self.project_root.as_ref() == Some(&old) {
            self.project_root = Some(path.clone());
        }
        let cfg = &self.config;
        self.files.for_each_file_mut(&mut |file| {
            let Some(name) = &file.doc.file_name else {
                return;
            };
            let Ok(absolute) = std::path::absolute(name) else {
                return;
            };
            let Ok(suffix) = absolute.strip_prefix(&old) else {
                return;
            };
            let new_name = if suffix.as_os_str().is_empty() {
                path.clone()
            } else {
                Path::new(&path).join(suffix).to_string_lossy().into_owned()
            };
            file.set_path(new_name, cfg);
        });
        self.update_cwd();
        Ok(())
    }
}
