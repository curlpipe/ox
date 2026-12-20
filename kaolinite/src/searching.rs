/// searching.rs - utilities to assist with searching a document
use crate::regex;
use crate::utils::Loc;
use regex::Regex;

/// Stores information about a match in a document
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Match {
    pub loc: Loc,
    pub text: String,
}

/// Struct to abstract searching
pub struct Searcher {
    pub re: Regex,
    capture_fallback: bool,
}

impl Searcher {
    /// Create a new searcher
    #[must_use]
    pub fn new(re: &str) -> Self {
        Self {
            re: regex!(re),
            capture_fallback: false,
        }
    }

    /// Keep the full match when an optional final group did not participate.
    #[must_use]
    pub fn with_capture_fallback(mut self) -> Self {
        self.capture_fallback = true;
        self
    }

    /// Find the next match, starting from the left hand side of the string
    pub fn lfind(&mut self, st: &str) -> Option<Match> {
        let found = if self.re.captures_len() == 1 {
            self.re.find(st)
        } else {
            self.captures(st).next()
        }?;
        Some(Self::character_match(found, st))
    }

    /// Find the next match, starting from the right hand side of the string
    pub fn rfind(&mut self, st: &str) -> Option<Match> {
        self.captures(st)
            .last()
            .map(|capture| Self::character_match(capture, st))
    }

    /// Finds all the matches to the left
    pub fn lfinds(&mut self, st: &str) -> Vec<Match> {
        self.captures(st)
            .map(|capture| Self::character_match(capture, st))
            .collect()
    }

    /// Finds all the matches to the left from a certain point onwards
    pub fn lfinds_raw(&mut self, st: &str) -> Vec<Match> {
        self.captures(st)
            .map(|capture| Match {
                loc: Loc::at(capture.start(), 0),
                text: capture.as_str().to_string(),
            })
            .collect()
    }

    /// Finds all the matches to the right
    pub fn rfinds(&mut self, st: &str) -> Vec<Match> {
        let mut matches = self.lfinds(st);
        matches.reverse();
        matches
    }

    /// Yield the final capture, with an optional fallback to the full match.
    fn captures<'a>(&self, st: &'a str) -> impl Iterator<Item = regex::Match<'a>> + use<'a, '_> {
        self.re
            .captures_iter(st)
            .filter_map(|capture| {
                capture.get(capture.len().saturating_sub(1)).or_else(|| {
                    if self.capture_fallback {
                        capture.get(0)
                    } else {
                        None
                    }
                })
            })
    }

    /// Convert the capture's byte offset into a document character offset.
    pub fn character_match(capture: regex::Match<'_>, st: &str) -> Match {
        Match {
            loc: Loc::at(Self::raw_to_char(capture.start(), st), 0),
            text: capture.as_str().to_string(),
        }
    }

    /// Converts a raw index into a character index, so that matches are in character indices
    #[must_use]
    pub fn raw_to_char(x: usize, st: &str) -> usize {
        for (acc_char, (acc_byte, _)) in st.char_indices().enumerate() {
            if acc_byte == x {
                return acc_char;
            }
        }
        st.chars().count()
    }

    /// Converts a character index into a byte offset.
    #[must_use]
    pub fn char_to_raw(x: usize, st: &str) -> usize {
        st.char_indices().nth(x).map_or(st.len(), |(byte, _)| byte)
    }
}
