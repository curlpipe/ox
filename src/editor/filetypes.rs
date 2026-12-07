/// Tools for managing and identifying file types
use crate::config;
use crate::editor::Config;
use kaolinite::utils::get_file_name;
use kaolinite::Document;
use std::path::Path;
use synoptic::{from_extension, Highlighter, Regex};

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
        doc.load_to(1);
        let path = doc.file_name.as_deref().unwrap_or_default();
        let extension = Path::new(path).extension().and_then(|ext| ext.to_str());
        let file_name = get_file_name(path).unwrap_or_default();
        let first_line = doc.lines.first().map(String::as_str).unwrap_or_default();
        self.types
            .iter()
            .find(|t| t.fits(extension.unwrap_or_default(), &file_name, first_line))
            .cloned()
    }

    pub fn identify_from_path(&self, path: &str) -> Option<FileType> {
        let extension = Path::new(path).extension()?.to_str().unwrap_or_default();
        let file_name = get_file_name(path).unwrap_or_default();
        self.types
            .iter()
            .find(|t| t.fits(extension, &file_name, ""))
            .cloned()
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
    pub modelines: Vec<String>,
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
    /// Determine whether a file fits with this file type
    pub fn fits(&self, extension: &str, file_name: &str, first_line: &str) -> bool {
        self.extensions.iter().any(|ext| ext == extension)
            || self.files.iter().any(|name| name == file_name)
            || self.modelines.iter().any(|modeline| {
                Regex::new(&format!("^{modeline}\\s*$"))
                    .is_ok_and(|regex| regex.is_match(first_line))
            })
    }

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
