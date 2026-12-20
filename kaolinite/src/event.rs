/// event.rs - manages editing events and provides tools for error handling
use crate::{document::Cursor, utils::Loc, Document};
use error_set::error_set;
use ropey::Rope;

/// A snapshot stores the state of a document at a certain time
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub content: Rope,
    pub cursor: Cursor,
    pub char_ptr: usize,
    pub secondary_cursors: Vec<Loc>,
}

/// Represents an editing event.
/// All possible editing events can be made up of a combination these events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Insert(Loc, String),
    Delete(Loc, String),
    InsertLine(usize, String),
    DeleteLine(usize, String),
    SplitDown(Loc),
    SpliceUp(Loc),
}

impl Event {
    /// Given an event, provide the opposite of that event (for purposes of undoing)
    #[must_use]
    pub fn reverse(self) -> Event {
        match self {
            Event::Insert(loc, ch) => Event::Delete(loc, ch),
            Event::Delete(loc, ch) => Event::Insert(loc, ch),
            Event::InsertLine(loc, st) => Event::DeleteLine(loc, st),
            Event::DeleteLine(loc, st) => Event::InsertLine(loc, st),
            Event::SplitDown(loc) => Event::SpliceUp(loc),
            Event::SpliceUp(loc) => Event::SplitDown(loc),
        }
    }

    /// Get the location of an event
    #[must_use]
    pub fn loc(&self) -> Loc {
        match self {
            Event::Insert(loc, _)
            | Event::Delete(loc, _)
            | Event::SplitDown(loc)
            | Event::SpliceUp(loc) => *loc,
            Event::InsertLine(loc, _) | Event::DeleteLine(loc, _) => Loc { x: 0, y: *loc },
        }
    }

    /// Work out if the event is of the same type
    #[must_use]
    pub fn same_type(&self, ev: &Self) -> bool {
        matches!(
            (self, ev),
            (&Event::Insert(_, _), &Event::Insert(_, _))
                | (&Event::Delete(_, _), &Event::Delete(_, _))
                | (&Event::InsertLine(_, _), &Event::InsertLine(_, _))
                | (&Event::DeleteLine(_, _), &Event::DeleteLine(_, _))
                | (&Event::SplitDown(_), &Event::SplitDown(_))
                | (&Event::SpliceUp(_), &Event::SpliceUp(_))
        )
    }
}

/// Represents various statuses of functions
#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    StartOfFile,
    EndOfFile,
    StartOfLine,
    EndOfLine,
    None,
}

/// Easy result type for unified error handling
pub type Result<T> = std::result::Result<T, Error>;

error_set! {
    /// Error enum for handling all possible errors
    Error := {
        #[display("I/O error: {0}")]
        Io(std::io::Error),
        #[display("Rope error: {0}")]
        Rope(ropey::Error),
        NoFileName,
        OutOfRange,
        ReadOnlyFile,
        #[display("File changed on disk. Use Save As to preserve your edits.")]
        ChangedOnDisk,
        #[display("Invalid UTF-8 was replaced. Use Save As to write a UTF-8 copy.")]
        Lossy
    }
}

/// For managing events for purposes of undo and redo
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct EventMgmt {
    /// Contains all the snapshots in the current timeline
    pub history: Vec<Snapshot>,
    /// Stores where the document currently is
    pub ptr: Option<usize>,
    /// Store where the file on the disk is currently at
    pub on_disk: Option<usize>,
    /// Saved contents remain available when editing replaces a redo branch.
    pub saved_content: Option<Rope>,
    /// Store the last event to occur (so that we can see if there is a change)
    pub last_event: Option<Event>,
    pub last_edit: Option<std::time::Instant>,
    /// Flag to force the file not to be with disk (i.e. file only exists in memory)
    pub force_not_with_disk: bool,
}

impl Document {
    #[must_use]
    pub fn take_snapshot(&self) -> Snapshot {
        Snapshot {
            content: self.file.clone(),
            cursor: self.cursor,
            char_ptr: self.char_ptr,
            secondary_cursors: self.secondary_cursors.clone(),
        }
    }

    pub fn apply_snapshot(&mut self, snapshot: Snapshot) {
        self.file = snapshot.content;
        self.cursor = snapshot.cursor;
        self.secondary_cursors = snapshot.secondary_cursors;
        self.update_eol();
        self.reload_lines();
        self.char_ptr = snapshot.char_ptr;
        self.cursor.loc.x = self.display_idx(&self.char_loc());
        self.cursor.selection_end.x = self.display_idx(&self.selection_anchor());
        self.bring_cursor_in_viewport();
        self.old_cursor = self.cursor.loc.x;
    }

    #[must_use]
    pub fn is_saved(&self) -> bool {
        self.event_mgmt.with_disk_content(&self.file)
    }
}

impl EventMgmt {
    /// Compare document contents, including snapshots that share a rope root.
    fn matches_content(&self, index: usize, content: &Rope) -> bool {
        self.history.get(index).is_some_and(|previous| {
            previous.content.is_instance(content) || &previous.content == content
        })
    }

    /// In the event of some changes, redo should be cleared
    pub fn clear_redo(&mut self) {
        if let Some(ptr) = self.ptr {
            self.history.drain(ptr + 1..);
            if self.on_disk.is_some_and(|index| index > ptr) {
                self.on_disk = None;
            }
        }
    }

    /// To be called when a snapshot needs to be registered
    pub fn commit(&mut self, snapshot: Snapshot) {
        self.last_event = None;
        self.last_edit = None;
        // Only commit when previous snapshot differs
        let ptr = self.ptr.unwrap_or(0);
        if !self.matches_content(ptr, &snapshot.content) {
            self.clear_redo();
            self.history.push(snapshot);
            self.ptr = Some(self.history.len().saturating_sub(1));
        }
    }

    /// To be called when writing to disk
    pub fn disk_write(&mut self, snapshot: &Snapshot) {
        self.force_not_with_disk = false;
        self.commit(snapshot.clone());
        self.on_disk = self.ptr;
        self.saved_content = Some(snapshot.content.clone());
    }

    /// A way to query whether we're currently up to date with the disk
    #[must_use]
    pub fn with_disk(&self, snapshot: &Snapshot) -> bool {
        self.with_disk_content(&snapshot.content)
    }

    fn with_disk_content(&self, content: &Rope) -> bool {
        if self.force_not_with_disk {
            false
        } else if let Some(saved) = &self.saved_content {
            saved.is_instance(content) || saved == content
        } else if let Some(disk) = self.on_disk {
            self.matches_content(disk, content)
        } else if self.history.is_empty() {
            true
        } else {
            self.matches_content(0, content)
        }
    }

    /// Get previous snapshot to restore to
    pub fn undo(&mut self, snapshot: Snapshot) -> Option<Snapshot> {
        self.ptr?;
        // Commit pending edits before moving back one entry in history.
        self.commit(snapshot);
        let previous = self.ptr?.checked_sub(1)?;
        self.ptr = Some(previous);
        self.history.get(previous).cloned()
    }

    /// Get snapshot that used to be in place
    pub fn redo(&mut self, snapshot: &Snapshot) -> Option<Snapshot> {
        let ptr = self.ptr?;
        // An edit since the undo discards the redo stack.
        if !self.matches_content(ptr, &snapshot.content) {
            self.clear_redo();
        }
        let next = self.history.get(ptr + 1)?.clone();
        self.last_event = None;
        self.ptr = Some(ptr + 1);
        Some(next)
    }
}
