/// Tools for placing all information about open files into one place
use crate::editor::FileType;
use kaolinite::utils::get_absolute_path;
#[cfg(not(target_os = "windows"))]
use crate::pty::Pty;
use crate::{
    config::LineNumbers,
    ui::{Edge, Rect},
};
use kaolinite::Document;
use kaolinite::Size;
#[cfg(not(target_os = "windows"))]
use std::sync::{Arc, Mutex};
use synoptic::Highlighter;

pub type Span = Vec<(Vec<usize>, Rect)>;

// File split structure
#[derive(Debug, Default)]
pub enum FileLayout {
    /// Splitting always creates a pair. Only the first share is stored since
    /// the other pane receives the remaining cells after the separator.
    Split {
        horizontal: bool,
        share: f64,
        children: Box<[Self; 2]>,
    },
    /// Single file container (and pointer for tabs)
    Atom(Vec<FileContainer>, usize),
    /// Placeholder for an empty file split
    #[default]
    None,
    /// Representing a terminal
    #[cfg(not(target_os = "windows"))]
    Terminal(Arc<Mutex<Pty>>),
    #[allow(dead_code)]
    #[cfg(target_os = "windows")]
    Terminal(()),
}

impl FileLayout {
    pub fn minimum(&self, lines: &LineNumbers, chrome: usize) -> Size {
        match self {
            Self::Split {
                horizontal,
                children,
                ..
            } => {
                let a = children[0].minimum(lines, chrome);
                let b = children[1].minimum(lines, chrome);
                if *horizontal {
                    Size {
                        w: a.w + b.w + 1,
                        h: a.h.max(b.h),
                    }
                } else {
                    Size {
                        w: a.w.max(b.w),
                        h: a.h + b.h + 1,
                    }
                }
            }
            Self::Atom(tabs, _) => {
                let longest = tabs.iter().map(|f| f.doc.len_lines()).max().unwrap_or(0);
                Size {
                    w: lines.gutter(longest) + 1,
                    h: chrome + 1,
                }
            }
            _ => Size { w: 1, h: 1 },
        }
    }

    /// Emit leaves directly in reading order. On any row, horizontal siblings
    /// are already left-to-right and at most one vertical sibling intersects.
    pub fn span(
        &self,
        area: Rect,
        lines: &LineNumbers,
        chrome: usize,
        path: &mut Vec<usize>,
        out: &mut Span,
    ) {
        if !area.visible() || matches!(self, Self::None) {
            return;
        }
        let Self::Split {
            horizontal,
            share,
            children,
        } = self
        else {
            out.push((path.clone(), area));
            return;
        };
        let axis = *horizontal;
        let available = area.axis(axis);
        let minimum = |child: &Self| Rect::from(child.minimum(lines, chrome)).axis(axis);
        // Existing document proportions include the one-cell separator.
        let desired = (available as f64 * share) as i64 - 1;
        let upper = (available - 1 - minimum(&children[1])).max(0);
        let length = desired.max(minimum(&children[0])).min(upper);
        let (a, _, b) = area.divide(axis, length);
        for (index, bounds) in [a, b].into_iter().enumerate() {
            path.push(index);
            children[index].span(bounds, lines, chrome, path, out);
            path.pop();
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Atom(files, _) => files.len(),
            Self::Split { children, .. } => children.iter().map(Self::len).sum(),
            _ => 0,
        }
    }

    pub fn n_atoms(&self) -> usize {
        match self {
            Self::Atom(_, _) => 1,
            Self::Split { children, .. } => children.iter().map(Self::n_atoms).sum(),
            _ => 0,
        }
    }

    /// Apply an operation to every open document, including other panes.
    pub fn for_each_file_mut(&mut self, apply: &mut impl FnMut(&mut FileContainer)) {
        match self {
            Self::Atom(files, _) => {
                for file in files {
                    apply(file);
                }
            }
            Self::Split { children, .. } => {
                for child in children.iter_mut() {
                    child.for_each_file_mut(apply);
                }
            }
            _ => (),
        }
    }

    /// Only copy the path when a matching tab is found.
    fn find_tab(
        &self,
        path: &mut Vec<usize>,
        select: &impl Fn(&[FileContainer]) -> Option<usize>,
    ) -> Option<(Vec<usize>, usize)> {
        match self {
            Self::Atom(files, _) => select(files).map(|index| (path.clone(), index)),
            Self::Split { children, .. } => {
                for (i, child) in children.iter().enumerate() {
                    path.push(i);
                    let found = child.find_tab(path, select);
                    path.pop();
                    if found.is_some() {
                        return found;
                    }
                }
                None
            }
            _ => None,
        }
    }

    pub fn empty_atom(&self) -> Option<Vec<usize>> {
        self.find_tab(&mut Vec::new(), &|files| files.is_empty().then_some(0))
            .map(|(path, _)| path)
    }

    // Hard links share content, but tree operations still target one path.
    pub fn find_document(&self, name: &str) -> Option<(Vec<usize>, usize)> {
        self.find_tab(&mut Vec::new(), &|files| {
            files.iter().position(|file| {
                file.doc.file_name.as_deref().is_some_and(|path| {
                    path == name
                        || (cfg!(windows) && path.eq_ignore_ascii_case(name))
                        || same_file::is_same_file(path, name).unwrap_or(false)
                })
            })
        })
    }

    pub fn find(&self, name: &str) -> Option<(Vec<usize>, usize)> {
        self.find_tab(&mut Vec::new(), &|files| {
            files.iter().position(|file| {
                file.doc.file_name.as_ref().is_some_and(|path| {
                    (!name.is_empty() && path == name)
                        || get_absolute_path(path).unwrap_or_default() == name
                })
            })
        })
    }

    /// Follow a path without copying or shifting its components.
    pub fn get_raw(&self, path: impl AsRef<[usize]>) -> Option<&Self> {
        let mut node = self;
        for &index in path.as_ref() {
            match node {
                Self::Split { children, .. } => node = children.get(index)?,
                _ => break,
            }
        }
        Some(node)
    }

    pub fn get_raw_mut(&mut self, path: impl AsRef<[usize]>) -> Option<&mut Self> {
        let mut node = self;
        for &index in path.as_ref() {
            match node {
                Self::Split { children, .. } => node = children.get_mut(index)?,
                _ => break,
            }
        }
        Some(node)
    }

    pub fn get_atom(&self, path: impl AsRef<[usize]>) -> Option<(&[FileContainer], usize)> {
        match self.get_raw(path)? {
            Self::Atom(tabs, current) => Some((tabs, *current)),
            _ => None,
        }
    }

    pub fn get_atom_mut(
        &mut self,
        path: impl AsRef<[usize]>,
    ) -> Option<(&mut Vec<FileContainer>, &mut usize)> {
        match self.get_raw_mut(path)? {
            Self::Atom(tabs, current) => Some((tabs, current)),
            _ => None,
        }
    }

    pub fn get_all(&self, path: impl AsRef<[usize]>) -> &[FileContainer] {
        self.get_atom(path).map_or(&[], |(tabs, _)| tabs)
    }

    /// Given an index, find the file container in the tree
    pub fn get(&self, idx: impl AsRef<[usize]>) -> Option<&FileContainer> {
        let (fcs, ptr) = self.get_atom(idx)?;
        fcs.get(ptr)
    }

    /// Given an index, find the file container in the tree
    pub fn get_mut(&mut self, idx: impl AsRef<[usize]>) -> Option<&mut FileContainer> {
        let (fcs, ptr) = self.get_atom_mut(idx)?;
        fcs.get_mut(*ptr)
    }

    /// In the currently active atom, move to a different document
    pub fn move_to(&mut self, path: Vec<usize>, ptr: usize) {
        if let Some((_, current)) = self.get_atom_mut(path) {
            *current = ptr;
        }
    }

    /// Replace the parent with the surviving sibling. If it is a subtree,
    /// focus its first leaf, preserving the previous split navigation order.
    pub fn close_pane(&mut self, path: &mut Vec<usize>) {
        let Some(index) = path.pop() else {
            *self = Self::None;
            return;
        };
        let Some(parent) = self.get_raw_mut(&*path) else {
            return;
        };
        let Self::Split { children, .. } = parent else {
            return;
        };
        *parent = std::mem::take(&mut children[1 - index]);
        let mut node = parent;
        while let Self::Split { children, .. } = node {
            path.push(0);
            node = &mut children[0];
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn terminal_rerender(&mut self) -> bool {
        match self {
            Self::Terminal(term) => std::mem::take(&mut term.lock().unwrap().force_rerender),
            Self::Split { children, .. } => children.iter_mut().any(Self::terminal_rerender),
            _ => false,
        }
    }

    pub fn split(&mut self, path: &mut Vec<usize>, edge: Edge, pane: Self) {
        let Some(node) = self.get_raw_mut(&*path) else {
            return;
        };
        match node {
            Self::None => *node = pane,
            _ => {
                let index = usize::from(!edge.first());
                let mut children = Box::new([pane, std::mem::take(node)]);
                children.swap(0, index);
                *node = Self::Split {
                    horizontal: edge.horizontal(),
                    share: 0.5,
                    children,
                };
                path.push(index);
            }
        }
    }

    /// Resize the nearest matching ancestor. Use the delta directly so
    /// rounding the sum of two shares cannot lose a column.
    pub fn resize(&mut self, path: &[usize], horizontal: bool, delta: f64) -> bool {
        let Self::Split {
            horizontal: axis,
            share,
            children,
        } = self
        else {
            return false;
        };
        let Some((&index, rest)) = path.split_first() else {
            return false;
        };
        if children[index].resize(rest, horizontal, delta) {
            return true;
        }
        if *axis != horizontal {
            return false;
        }
        let next = if index == 0 {
            *share + delta
        } else {
            *share - delta
        };
        // Layout enforces the minimum visible size of both children.
        *share = next.clamp(0.0, 1.0);
        true
    }
}

/// Container for a file
#[derive(Debug, Clone)]
pub struct FileContainer {
    /// Document (stores kaolinite information)
    pub doc: Document,
    /// Highlighter (stores synoptic information)
    pub highlighter: Highlighter,
    /// File type (stores which file type this file is)
    pub file_type: Option<FileType>,
    pub explicit_type: bool,
}

impl Default for FileContainer {
    fn default() -> Self {
        Self {
            doc: Document::new(Size { w: 10, h: 10 }),
            highlighter: Highlighter::new(4),
            file_type: None,
            explicit_type: false,
        }
    }
}
