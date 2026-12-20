use crate::document::Cursor;
use crate::event::{Error, EventMgmt, Result};
use crate::map::{CharMap, form_width_maps};
use crate::utils::{canonical_path_name, split_line_ending};
use crate::{Document, Loc, Size};
use ropey::{Rope, RopeBuilder};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

/// A staged copy keeps its own baseline until the editor switches tabs.
pub struct SavedCopy {
    name: String,
    modified: std::time::SystemTime,
    content: Rope,
}

/// A document info struct to store information about the file it represents
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DocumentInfo {
    /// Whether or not the document can be edited
    pub read_only: bool,
    /// Invalid UTF-8 was replaced on load. Never overwrite the original.
    pub lossy: bool,
    bom: bool,
    pub crlf: bool,
    /// Whether the final rope line contains text without a line ending.
    pub eol: bool,
    /// Contains the number of lines buffered into the document
    pub loaded_to: usize,
}

impl Document {
    /// Creates a new, empty document with no file name.
    #[cfg(not(tarpaulin_include))]
    #[must_use]
    pub fn new(size: Size) -> Self {
        Self {
            file: Rope::from_str("\n"),
            lines: vec![String::new()],
            dbl_map: CharMap::default(),
            tab_map: CharMap::default(),
            zero_map: CharMap::default(),
            file_name: None,
            disk_stamp: None,
            cursor: Cursor::default(),
            offset: Loc::default(),
            size,
            char_ptr: 0,
            event_mgmt: EventMgmt::default(),
            tab_width: 4,
            old_cursor: 0,
            in_redo: false,
            info: DocumentInfo {
                loaded_to: 1,
                eol: false,
                read_only: false,
                lossy: false,
                bom: false,
                crlf: false,
            },
            secondary_cursors: vec![],
        }
    }

    /// Open a document from a file name.
    /// Reads the full file into a rope. Display lines are prepared separately by `load_to`.
    /// # Errors
    /// Returns an error when file doesn't exist, or has incorrect permissions.
    /// Read errors are returned to the caller. Invalid UTF-8 is replaced with U+FFFD.
    #[cfg(not(tarpaulin_include))]
    pub fn open<S: Into<String>>(size: Size, file_name: S) -> Result<Self> {
        let file_name = file_name.into();
        let full_path = std::fs::canonicalize(&file_name)?;
        let mut builder = RopeBuilder::new();
        let source = File::open(&full_path)?;
        let metadata = source.metadata()?;
        let disk_stamp = metadata
            .modified()
            .ok()
            .map(|modified| (metadata.len(), modified));
        let lossy = read_rope(source, &mut builder)?;
        let mut file = builder.finish();
        let bom = file.get_char(0) == Some('\u{feff}');
        if bom {
            file.remove(..1);
        }
        let first = file.line(0);
        let crlf = first.len_chars() >= 2 && first.char(first.len_chars() - 2) == '\r'
            && first.char(first.len_chars() - 1) == '\n';
        Ok(Self {
            info: DocumentInfo {
                loaded_to: 0,
                eol: file.line(file.len_lines() - 1).len_bytes() != 0,
                lossy,
                bom,
                crlf,
                read_only: metadata.permissions().readonly(),
            },
            event_mgmt: EventMgmt {
                saved_content: Some(file.clone()),
                ..EventMgmt::default()
            },
            file,
            lines: vec![],
            dbl_map: CharMap::default(),
            tab_map: CharMap::default(),
            zero_map: CharMap::default(),
            file_name: Some(canonical_path_name(&full_path)),
            disk_stamp,
            cursor: Cursor::default(),
            offset: Loc::default(),
            size,
            char_ptr: 0,
            tab_width: 4,
            old_cursor: 0,
            in_redo: false,
            secondary_cursors: vec![],
        })
    }

    // Keep the UTF-8 signature out of editable text and undo history.
    fn disk_content(&self, text: &Rope) -> Rope {
        let mut content = text.clone();
        if self.info.bom {
            content.insert(0, "\u{feff}");
        }
        content
    }

    /// Check both metadata and bytes, even if a writer restored the timestamp.
    pub fn check_disk(&self) -> Result<()> {
        let Some(name) = &self.file_name else {
            return Ok(());
        };
        let file = match File::open(name) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return if self.disk_stamp.is_none() {
                    Ok(())
                } else {
                    Err(Error::ChangedOnDisk)
                };
            }
            Err(err) => return Err(err.into()),
        };
        let metadata = file.metadata()?;
        if self.disk_stamp != Some((metadata.len(), metadata.modified()?)) {
            return Err(Error::ChangedOnDisk);
        }
        if !self.info.lossy {
            let saved = self
                .event_mgmt
                .saved_content
                .as_ref()
                .ok_or(Error::ChangedOnDisk)?;
            verify_contents(file, &self.disk_content(saved))?;
        }
        Ok(())
    }

    /// Save only after staging all bytes and checking the original.
    pub fn save(&mut self) -> Result<()> {
        self.ensure_writable()?;
        let name = self.file_name.as_deref().ok_or(Error::NoFileName)?;
        if self.info.lossy {
            return Err(Error::Lossy);
        }
        if self.disk_stamp.is_none() {
            self.save_new(name)?;
        } else {
            if self.is_saved() {
                return Ok(());
            }
            let original = File::options()
                .read(true)
                .write(true)
                .open(name)
                .map_err(|err| {
                    if err.kind() == io::ErrorKind::NotFound {
                        Error::ChangedOnDisk
                    } else {
                        err.into()
                    }
                })?;
            let mut staged = self.stage(name)?;
            staged
                .as_file()
                .set_permissions(original.metadata()?.permissions())?;
            self.check_disk()?;
            if has_links(&original)? {
                // Replacing one directory entry would split a hard-link group.
                // Keep the verified rope for rollback if an in-place write fails.
                let saved = self
                    .event_mgmt
                    .saved_content
                    .as_ref()
                    .ok_or(Error::ChangedOnDisk)?;
                let mut original = original;
                staged.rewind()?;
                let result = io::copy(&mut staged, &mut original)
                    .and_then(|len| original.set_len(len))
                    .and_then(|()| original.sync_all());
                if let Err(err) = result {
                    original.rewind()?;
                    let saved = self.disk_content(saved);
                    saved.write_to(&mut original)?;
                    original.set_len(saved.len_bytes() as u64)?;
                    original.sync_all()?;
                    drop(original);
                    self.disk_stamp = stamp(name);
                    return Err(err.into());
                }
            } else {
                drop(original);
                staged.persist(name).map_err(|e| e.error)?;
            }
        }
        self.mark_saved();
        Ok(())
    }

    /// Update the disk baseline after saving or assigning a newly saved filename.
    pub fn mark_saved(&mut self) {
        self.disk_stamp = self.file_name.as_deref().and_then(stamp);
        self.event_mgmt.disk_write(&self.take_snapshot());
    }

    /// Verify a Save As destination before replacing the current baseline.
    pub fn adopt_copy(&mut self, copy: SavedCopy) -> Result<()> {
        let file = File::open(&copy.name)?;
        if file.metadata()?.modified()? != copy.modified {
            return Err(Error::ChangedOnDisk);
        }
        let content = self.disk_content(&copy.content);
        verify_contents(file, &content)?;
        self.disk_stamp = Some((content.len_bytes() as u64, copy.modified));
        self.file_name = Some(copy.name);
        self.info.lossy = false;
        self.info.read_only = false;
        let mut snapshot = self.take_snapshot();
        snapshot.content = copy.content;
        self.event_mgmt.disk_write(&snapshot);
        Ok(())
    }

    /// Save to a specified file.
    pub fn save_as(&self, file_name: &str) -> Result<()> {
        self.ensure_writable()?;
        if !Path::new(file_name).try_exists()? {
            return self.save_new(file_name);
        }
        let mut target = Self::open(self.size, file_name)?;
        target.file = self.file.clone();
        target.save()
    }

    /// Export a copy without modifying or overwriting the source.
    pub fn save_new(&self, file_name: &str) -> Result<()> {
        self.save_copy(file_name).map(drop)
    }

    /// Save to a new path and retain the exact contents written for a later switch.
    pub fn save_copy(&self, file_name: &str) -> Result<SavedCopy> {
        self.stage(file_name)?
            .persist_noclobber(file_name)
            .map_err(|e| e.error)?;
        Ok(SavedCopy {
            name: file_name.into(),
            modified: fs::metadata(file_name)?.modified()?,
            content: self.file.clone(),
        })
    }

    fn stage(&self, name: &str) -> Result<tempfile::NamedTempFile> {
        let parent = Path::new(name)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Keep replacement data private until the original mode is applied.
            if !Path::new(name).try_exists()? {
                builder.permissions(fs::Permissions::from_mode(0o666));
            }
        }
        let file = builder.prefix(".ox-").tempfile_in(parent)?;
        let mut writer = BufWriter::new(file.as_file());
        self.disk_content(&self.file).write_to(&mut writer)?;
        writer.flush()?;
        drop(writer);
        file.as_file().sync_all()?;
        Ok(file)
    }

    /// Prepare the line text and character-width caches up to an exclusive index.
    /// This reads from the in-memory rope and retains previously prepared lines.
    /// Methods that use the display cache require the relevant lines to be prepared.
    pub fn load_to(&mut self, to: usize) {
        if to <= self.info.loaded_to {
            return;
        }
        let to = to.min(self.file.len_lines());
        if to <= self.info.loaded_to {
            return;
        }
        self.lines.reserve(to - self.info.loaded_to);
        // Cache each display line without its separator and register its width exceptions.
        for (index, line) in (self.info.loaded_to..to).zip(self.file.lines_at(self.info.loaded_to))
        {
            let mut line = line
                .as_str()
                .map_or_else(|| String::from(line), str::to_owned);
            line.truncate(split_line_ending(&line).0.len());
            let (double_width, tabs, zero_width) = form_width_maps(&line, self.tab_width);
            self.dbl_map.insert(index, double_width);
            self.tab_map.insert(index, tabs);
            self.zero_map.insert(index, zero_width);
            self.lines.push(line);
        }
        self.info.loaded_to = to;
    }
}

fn stamp(name: &str) -> Option<(u64, std::time::SystemTime)> {
    let metadata = fs::metadata(name).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

fn has_links(file: &File) -> io::Result<bool> {
    #[cfg(windows)]
    return Ok(winapi_util::file::information(file)?.number_of_links() > 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata()?.nlink() > 1)
    }
    #[cfg(not(any(unix, windows)))]
    Ok(false)
}

fn verify_contents(file: File, expected: &Rope) -> Result<()> {
    if file.metadata()?.len() != expected.len_bytes() as u64 {
        return Err(Error::ChangedOnDisk);
    }
    let mut reader = BufReader::new(file);
    let mut buffer = [0u8; 8192];
    for chunk in expected.chunks() {
        for bytes in chunk.as_bytes().chunks(buffer.len()) {
            let actual = &mut buffer[..bytes.len()];
            reader.read_exact(actual)?;
            if actual != bytes {
                return Err(Error::ChangedOnDisk);
            }
        }
    }
    if !reader.fill_buf()?.is_empty() {
        return Err(Error::ChangedOnDisk);
    }
    Ok(())
}

/// Decode UTF-8 lossily, returning the content read so far if the reader fails.
pub fn load_rope_from_reader<T: Read + BufRead>(reader: T) -> Rope {
    let mut builder = RopeBuilder::new();
    let _ = read_rope(reader, &mut builder);
    builder.finish()
}

/// Stream into the rope without keeping a second copy of the file in a string.
fn read_rope(mut reader: impl Read, builder: &mut RopeBuilder) -> io::Result<bool> {
    let mut lossy = false;
    let mut buffer = [0; 64 * 1024];
    let mut carry = 0; // Bytes of a partial UTF-8 sequence retained from the previous read.
    loop {
        let read = loop {
            match reader.read(&mut buffer[carry..]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result,
            }
        };
        let count = match read {
            Ok(count) if count > 0 => count,
            result => {
                // At EOF or on a read error, finish any incomplete character lossily.
                if carry != 0 {
                    builder.append("\u{FFFD}");
                }
                return result.map(|_| lossy || carry != 0);
            }
        };

        // Combine leftover bytes with the current chunk.
        let end = carry + count;
        let mut remaining = &buffer[..end];
        carry = 0;
        while !remaining.is_empty() {
            match std::str::from_utf8(remaining) {
                Ok(text) => {
                    builder.append(text);
                    break;
                }
                Err(error) => {
                    // Append valid text before handling the invalid or incomplete sequence.
                    let (valid, rest) = remaining.split_at(error.valid_up_to());
                    builder.append(std::str::from_utf8(valid).expect("validated UTF-8 prefix"));
                    if let Some(invalid_len) = error.error_len() {
                        lossy = true;
                        builder.append("\u{FFFD}");
                        remaining = &rest[invalid_len..];
                    } else {
                        // A UTF-8 character can straddle two reads. Keep up to three bytes.
                        carry = rest.len();
                        break;
                    }
                }
            }
        }
        if carry != 0 {
            buffer.copy_within(end - carry..end, 0);
        }
    }
}
