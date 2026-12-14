/// Tools for managing and identifying file types
use crate::config;
use crate::editor::Config;
use kaolinite::utils::get_file_name;
use kaolinite::Document;
use std::path::Path;
use std::sync::OnceLock;
use synoptic::{from_extension, Highlighter, Regex};

/// A configured modeline regex, compiled on its first use and reused on later opens.
#[derive(Debug, Clone)]
pub struct Modeline {
    pattern: String,
    regex: OnceLock<Option<Regex>>,
}

impl From<String> for Modeline {
    fn from(pattern: String) -> Self {
        Self {
            pattern,
            regex: OnceLock::new(),
        }
    }
}

impl Modeline {
    fn matches(&self, line: &str) -> bool {
        let regex = self.regex.get_or_init(|| Regex::new(&format!("^(?:{})\\s*$", self.pattern)).ok());
        match regex {
            Some(regex) => regex.is_match(line),
            None => false,
        }
    }
}

/// A struct to store different file types and provide utilities for finding the correct one
#[derive(Default, Debug, Clone)]
pub struct FileTypes {
    /// The file types available
    pub types: Vec<FileType>,
}

impl FileTypes {
    pub fn identify(&self, doc: &mut Document) -> Option<FileType> {
        if self.types.is_empty() {
            return None;
        }
        // First we check the modeline, and return if present
        if let Some(file_type) = self.identify_by_modeline(doc) {
            return Some(file_type);
        }
        // If not, we check the file name and extension
        let path = doc.file_name.as_deref()?;
        self.identify_from_path(path)
    }

    fn identify_by_modeline(&self, doc: &mut Document) -> Option<FileType> {
        doc.load_to(1);
        let first_line = doc.lines.first()?;
        for file_type in &self.types {
            for modeline in &file_type.modelines {
                if modeline.matches(first_line) {
                    return Some(file_type.clone());
                }
            }
        }
        None
    }

    pub fn identify_from_path(&self, path: &str) -> Option<FileType> {
        if let Some(file_name) = get_file_name(path) {
            for file_type in &self.types {
                if file_type.files.contains(&file_name) {
                    return Some(file_type.clone());
                }
            }
            if cfg!(windows) {
                for file_type in &self.types {
                    for name in &file_type.files {
                        if name.eq_ignore_ascii_case(&file_name) {
                            return Some(file_type.clone());
                        }
                    }
                }
            }
        }

        let extension = Path::new(path).extension()?.to_str()?;
        for file_type in &self.types {
            for known_extension in &file_type.extensions {
                if known_extension == extension {
                    return Some(file_type.clone());
                }
            }
        }
        // Try this after exact matches, since .c and .C can differ.
        if cfg!(windows) {
            for file_type in &self.types {
                for known_extension in &file_type.extensions {
                    if known_extension.eq_ignore_ascii_case(extension) {
                        return Some(file_type.clone());
                    }
                }
            }
        }
        None
    }

    pub fn get_name(&self, name: &str) -> Option<FileType> {
        self.types.iter().find(|t| t.name == name).cloned()
    }
}

/// An struct to represent the characteristics of a file type
#[derive(Debug, Clone)]
pub struct FileType {
    /// The name of the file type
    pub name: String,
    /// The icon representing the file type
    pub icon: String,
    /// The file names that files of this type exhibit
    pub files: Vec<String>,
    /// The extensions that files of this type have
    pub extensions: Vec<String>,
    /// The modelines that files of this type have
    pub modelines: Vec<Modeline>,
    /// The colour associated with this file type
    pub color: String,
}

impl Default for FileType {
    fn default() -> Self {
        FileType {
            name: "Unknown".to_string(),
            icon: "󰈙 ".to_string(),
            files: vec![],
            extensions: vec![],
            modelines: vec![],
            color: "grey".to_string(),
        }
    }
}

impl FileType {
    /// Identify the correct highlighter to use
    pub fn get_highlighter(&self, config: &Config, tab_width: usize) -> Highlighter {
        if let Some(highlighter) = config!(config, syntax).user_rules.get(&self.name) {
            // The user has defined their own syntax highlighter for this file type
            highlighter.clone()
        } else {
            // The user hasn't defined their own syntax highlighter, use synoptic builtins
            for ext in &self.extensions {
                if let Some(h) = from_extension(ext, tab_width) {
                    return h;
                }
            }
            Highlighter::new(tab_width)
        }
    }
}
