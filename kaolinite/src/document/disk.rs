use crate::document::Cursor;
use crate::event::{Error, EventMgmt, Result};
use crate::map::{form_width_maps, CharMap};
use crate::utils::{canonical_path_name, split_line_ending};
use crate::{Document, Loc, Size};
use ropey::{Rope, RopeBuilder};
use std::fs::File;
use std::io::{self, BufRead, BufWriter, Read, Write};

/// A document info struct to store information about the file it represents
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DocumentInfo {
    /// Whether or not the document can be edited
    pub read_only: bool,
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
        let disk_stamp = metadata.modified().ok().map(|modified| (metadata.len(), modified));
        read_rope(source, &mut builder)?;
        let file = builder.finish();
        Ok(Self {
            info: DocumentInfo {
                loaded_to: 0,
                eol: file.line(file.len_lines() - 1).len_bytes() != 0,
                read_only: metadata.permissions().readonly(),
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
            event_mgmt: EventMgmt::default(),
            tab_width: 4,
            old_cursor: 0,
            in_redo: false,
            secondary_cursors: vec![],
        })
    }

    /// Save back to the file the document was opened from.
    /// # Errors
    /// Returns an error if the file fails to write, due to permissions
    /// or character set issues.
    pub fn save(&mut self) -> Result<()> {
        if self.info.read_only {
            Err(Error::ReadOnlyFile)
        } else if let Some(file_name) = &self.file_name {
            let file = match File::options().read(true).write(true).open(file_name) {
                Ok(file) => {
                    let metadata = file.metadata()?;
                    if self.disk_stamp != Some((metadata.len(), metadata.modified()?)) {
                        return Err(Error::ChangedOnDisk);
                    }
                    file.set_len(0)?;
                    file
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound && self.disk_stamp.is_none() => {
                    File::create_new(file_name)?
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(Error::ChangedOnDisk),
                Err(err) => return Err(err.into()),
            };
            self.write_file(file)?;
            self.mark_saved();
            Ok(())
        } else {
            Err(Error::NoFileName)
        }
    }

    /// Update the disk baseline after saving or assigning a newly saved filename.
    pub fn mark_saved(&mut self) {
        self.disk_stamp = self.file_name.as_ref().and_then(|name| {
            let metadata = std::fs::metadata(name).ok()?;
            Some((metadata.len(), metadata.modified().ok()?))
        });
        self.event_mgmt.disk_write(&self.take_snapshot());
    }

    /// Save to a specified file.
    /// # Errors
    /// Returns an error if the file fails to write, due to permissions
    /// or character set issues.
    pub fn save_as(&self, file_name: &str) -> Result<()> {
        self.ensure_writable()?;
        self.write_file(File::create(file_name)?)
    }

    /// Save to a new file, failing if the destination already exists.
    pub fn save_new(&self, file_name: &str) -> Result<()> {
        self.ensure_writable()?;
        self.write_file(File::create_new(file_name)?)
    }

    fn write_file(&self, file: File) -> Result<()> {
        let mut writer = BufWriter::new(file);
        self.file.write_to(&mut writer)?;
        writer.flush()?;
        Ok(())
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
        for (index, line) in (self.info.loaded_to..to).zip(self.file.lines_at(self.info.loaded_to)) {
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

/// Decode UTF-8 lossily, returning the content read so far if the reader fails.
pub fn load_rope_from_reader<T: Read + BufRead>(reader: T) -> Rope {
    let mut builder = RopeBuilder::new();
    let _ = read_rope(reader, &mut builder);
    builder.finish()
}

/// Stream into the rope without keeping a second copy of the file in a string.
fn read_rope(mut reader: impl Read, builder: &mut RopeBuilder) -> io::Result<()> {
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
                return result.map(|_| ());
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
