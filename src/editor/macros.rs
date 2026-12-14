/// Tools for recording and playing back macros for bulk editing
use crate::events::EditorInput;
use crossterm::event::Event as CEvent;
use kaolinite::{Document, Loc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentMouse {
    caret: Loc,
    anchor: Loc,
    secondary_cursors: Vec<Loc>,
}

impl DocumentMouse {
    pub fn capture(doc: &Document) -> Self {
        let anchor = doc.cursor.selection_end;
        Self {
            caret: doc.char_loc(),
            anchor: Loc::at(doc.character_idx(&anchor), anchor.y),
            secondary_cursors: doc.secondary_cursors.clone(),
        }
    }

    pub fn apply(self, doc: &mut Document) {
        // Save the direction of the selection as well as its extent.
        doc.move_to(&self.anchor);
        doc.select_to(&self.caret);
        doc.old_cursor = doc.loc().x;
        doc.secondary_cursors = self
            .secondary_cursors
            .into_iter()
            .filter(|loc| loc != &doc.char_loc() && doc.out_of_range(loc.x, loc.y).is_ok())
            .collect();
    }
}

/// Macro manager struct
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MacroMan {
    pub sequence: Vec<EditorInput>,
    pub recording: bool,
    pub playing: bool,
    pub ptr: usize,
    pub just_completed: bool,
    pub reps: usize,
    pub event_start: Option<usize>,
}

impl MacroMan {
    /// Register an event
    pub fn register(&mut self, ev: CEvent) {
        if self.recording && matches!(ev, CEvent::Key(_) | CEvent::Paste(_)) {
            self.sequence.push(EditorInput::Terminal(ev));
        }
    }

    /// Activate recording
    pub fn record(&mut self) {
        if self.recording {
            self.discard_invocation();
            return;
        }
        if self.playing {
            return;
        }
        self.just_completed = false;
        self.sequence.clear();
        self.recording = true;
    }

    /// Stop recording
    pub fn finish(&mut self) {
        if self.recording {
            self.discard_invocation();
        }
        self.just_completed = false;
        self.recording = false;
    }

    /// Activate macro
    pub fn play(&mut self, reps: usize) -> bool {
        if self.recording {
            self.discard_invocation();
            return false;
        }
        if reps == 0 || self.sequence.is_empty() || self.playing {
            return false;
        }
        self.reps = reps;
        self.just_completed = false;
        self.playing = true;
        self.ptr = 0;
        true
    }

    /// Get next event from macro man
    pub fn next(&mut self) -> Option<EditorInput> {
        self.just_completed = false;
        if self.reps == 0 {
            self.playing = false;
        }
        if self.playing {
            let result = self.sequence.get(self.ptr).cloned();
            self.ptr += 1;
            if self.ptr >= self.sequence.len() {
                self.reps = self.reps.saturating_sub(1);
                self.ptr = 0;
                self.just_completed = true;
            }
            result
        } else {
            None
        }
    }

    /// Drop the key or command that invoked a macro operation while recording.
    fn discard_invocation(&mut self) {
        if let Some(start) = self.event_start {
            self.sequence.truncate(start);
        }
    }
}
