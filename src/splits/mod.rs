//! Retained plugin splits. All coordinates are absolute terminal cells.
use crate::{
    Editor, Feedback, config,
    ui::{Edge, Rect},
};
use crossterm::style::Color;
use kaolinite::{Loc, Size};
use mlua::{AnyUserData, Error, Function, Lua, Result};
use std::collections::HashMap;
use std::{cell::Cell as BoundsCell, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod bindings;
mod input;
mod paint;
pub use bindings::Ui;
pub use input::route;

const MAX_BYTES: usize = 1 << 20;
const MAX_ELEMENTS: usize = 4096;

#[derive(Default)]
pub struct Splits {
    list: Vec<Split>,
    next: u64,
    active: Option<u64>,
    pub screen: Option<Size>,
    cursor: Option<Loc>,
}

#[derive(Default)]
struct Split {
    id: String,
    serial: u64,
    edge: Option<Edge>, // None covers the full editor.
    size: Length,
    close_on_empty: bool,
    resize: Option<(i64, i64, Function)>,
    min_w: i64,
    min_h: i64,
    bg: Option<Color>,
    theme: Theme,
    keys: HashMap<String, Function>,
    area: Rc<BoundsCell<Rect>>,
    separator: Rect,
    widgets: Vec<Widget>,
    // Back to front for painting, front to back for pointer events.
    paint_order: Vec<usize>,
    warned_roots: usize,
    focus: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Input,
    Container,
}

#[derive(Default)]
struct Theme {
    background: Option<Color>,
    text: Style,
    input: Style,
    container: Style,
}

impl Theme {
    fn style(&self, kind: Kind) -> &Style {
        match kind {
            Kind::Text => &self.text,
            Kind::Input => &self.input,
            Kind::Container => &self.container,
        }
    }
}

#[derive(Default, Clone)]
enum Direction {
    #[default]
    Vertical,
    Horizontal,
    Responsive(Function),
}

#[derive(Clone, Copy)]
enum Length {
    Cells(i64),
    Percent(f64),
}

impl Default for Length {
    fn default() -> Self {
        Self::Cells(0)
    }
}

impl Length {
    // Positions include both endpoints. Sizes count cells and round down.
    fn position(self, axis: i64) -> i64 {
        match self {
            Self::Cells(n) => n,
            Self::Percent(p) => ((axis - 1) as f64 * p / 100.0).round() as i64,
        }
    }

    fn resolve(self, axis: i64) -> i64 {
        match self {
            Self::Cells(n) => n,
            Self::Percent(p) => (axis as f64 * p / 100.0).floor() as i64,
        }
    }
}

#[derive(Default, Clone)]
struct Style {
    x: Option<Length>,
    y: Option<Length>,
    anchor: Option<String>,
    width: Option<Length>,
    height: Option<Length>,
    fg: Option<Color>,
    bg: Option<Color>,
    border: String,
    border_fg: Option<Color>,
    border_bg: Option<Color>,
    padding: i64,
    gap: i64,
    row_height: Option<Length>,
    column_width: Option<Length>,
    wrap: bool,
    focusable: bool,
    focus_fg: Option<Color>,
    focus_bg: Option<Color>,
    focus_text: Option<String>,
    direction: Direction,
    placeholder: String,
    placeholder_fg: Option<Color>,
}

impl Style {
    fn placed(&self) -> bool {
        self.x.is_some() || self.y.is_some() || self.anchor.is_some()
    }

    fn rim(&self) -> i64 {
        i64::from(!self.border.is_empty() && self.border != "none")
    }
}

struct Widget {
    kind: Kind,
    style: Style,
    text: String,
    handle: AnyUserData,
    nested: bool,
    children: Vec<usize>,
    events: HashMap<String, Function>,
    keys: HashMap<String, Function>,
    bounds: Rect,
    caret: usize,
    scroll: BoundsCell<usize>,
}

// Layout and paint must agree on every break, including empty and trailing lines.
fn text_rows(text: &str, wrap: bool, columns: i64) -> impl Iterator<Item = &str> {
    text.split('\n').flat_map(move |line| {
        let mut rest = Some(line);
        std::iter::from_fn(move || {
            let line = rest.take()?;
            if !wrap || columns <= 0 {
                return Some(line);
            }
            let mut used = 0;
            let mut space = None;
            for (i, glyph) in line.grapheme_indices(true) {
                if i > 0 && glyph == " " {
                    space = Some(i);
                }
                used += glyph.width() as i64;
                if used > columns {
                    // Consume even an oversized glyph so a one-cell box always advances.
                    let end = space.unwrap_or(if i == 0 { glyph.len() } else { i });
                    let tail = line[end..].trim_start_matches(' ');
                    rest = (!tail.is_empty()).then_some(tail);
                    return Some(line[..end].trim_end_matches(' '));
                }
            }
            Some(line)
        })
    })
}

impl Widget {
    // None reserves a share of the free space on that axis.
    fn measure_width(&self, parent: Option<&Style>, area: Rect) -> Option<i64> {
        let s = &self.style;
        let rim = 2 * s.rim();
        match s.width.or_else(|| parent.and_then(|p| p.column_width)) {
            _ if parent.is_some() && self.kind == Kind::Input => None,
            Some(length) => Some(length.resolve(area.w)),
            None if self.kind == Kind::Container => None,
            None => {
                let w = self
                    .text
                    .split('\n')
                    .map(UnicodeWidthStr::width)
                    .max()
                    .unwrap_or(0);
                let inner = if self.kind == Kind::Input {
                    w.max(s.placeholder.width()) + 1
                } else {
                    w
                };
                Some(inner as i64 + rim)
            }
        }
    }

    fn measure_height(&self, parent: Option<&Style>, area: Rect, width: i64) -> Option<i64> {
        let s = &self.style;
        let rim = 2 * s.rim();
        match s.height.or_else(|| parent.and_then(|p| p.row_height)) {
            Some(length) => Some(length.resolve(area.h)),
            None if self.kind == Kind::Container => None,
            None => Some(text_rows(&self.text, s.wrap, width - rim).count() as i64 + rim),
        }
    }

    fn focusable(&self) -> bool {
        self.kind == Kind::Input || (self.kind == Kind::Text && self.style.focusable)
    }
}

fn clean(text: &str, multiline: bool) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' if multiline => Some(c),
            '\n' | '\t' => Some(' '),
            _ if c.is_control() => None,
            _ => Some(c),
        })
        .collect()
}

impl Split {
    fn allocate(&self, rest: Rect, min: Size) -> Result<(Rect, Rect, Rect)> {
        // A full-screen view covers the document tree without resizing its files.
        let Some(edge) = self.edge else {
            if rest.w < self.min_w || rest.h < self.min_h {
                return Err(Error::runtime(format!(
                    "split {} is {}x{} (requires {}x{})",
                    self.id, rest.w, rest.h, self.min_w, self.min_h
                )));
            }
            return Ok((rest, Rect::default(), Rect::default()));
        };
        let horizontal = edge.horizontal();
        let first = edge.first();
        let available = rest.axis(horizontal);
        let length = if let Length::Cells(cells) = self.size {
            // Reserve the document minimum and one separator before sizing a sidebar.
            let minimum = if horizontal { min.w } else { min.h };
            cells.min(available - minimum as i64 - 1).max(0)
        } else {
            self.size.resolve(available)
        };
        let first_length = if first {
            length
        } else {
            available - length - 1
        };
        let (a, bar, b) = rest.divide(horizontal, first_length);
        let (area, rest) = if first { (a, b) } else { (b, a) };
        if area.w < self.min_w
            || area.h < self.min_h
            || rest.w < min.w as i64
            || rest.h < min.h as i64
        {
            return Err(Error::runtime(format!(
                "split {} is {}x{} (requires {}x{}), remaining editor {}x{} (requires {}x{})",
                self.id,
                area.w,
                area.h,
                self.min_w,
                self.min_h,
                rest.w.max(0),
                rest.h.max(0),
                min.w,
                min.h
            )));
        }
        Ok((area, bar, rest))
    }

    // Use an explicit stack so nested containers do not consume the call stack.
    fn layout(&mut self, warning: &mut Option<String>, conflicts: &mut Vec<String>) {
        self.paint_order.clear();
        // Lua creates child containers before their enclosing container.
        // Only the completed tree at frame time tells us which ones compete.
        let mut roots = 0;
        let mut stack = Vec::new();
        for (i, w) in self.widgets.iter_mut().enumerate() {
            w.bounds = Rect::default();
            if !w.nested {
                // Absolute labels and inputs share the split's coordinate system.
                // They neither claim a layout root nor consume a container slot.
                if w.kind == Kind::Container {
                    roots += 1;
                }
                stack.push((i, self.area.get()));
            }
        }
        // A conflict is recoverable. Keep both trees alive, but avoid replacing
        // subsequent editor feedback on every redraw of the same layout.
        if roots > 1 && roots != self.warned_roots {
            conflicts.push(format!("Split {} has {roots} root containers", self.id));
        }
        self.warned_roots = roots;

        // Visit roots in creation order, and each parent before its children.
        stack.reverse();
        while let Some((i, slot)) = stack.pop() {
            if !slot.visible() {
                continue;
            }
            let widget = &mut self.widgets[i];
            let s = &widget.style;
            let mut b = slot;
            if !widget.nested {
                let w = widget.measure_width(None, slot);
                b.w = w.unwrap_or(slot.w);
                if s.wrap && s.width.is_none() {
                    b.w = b.w.min(slot.w);
                }
                b.h = widget.measure_height(None, slot, b.w).unwrap_or(slot.h);
                if widget.kind == Kind::Container {
                    b.w = b.w.min(slot.w);
                    b.h = b.h.min(slot.h);
                } else {
                    b.x += s.x.unwrap_or_default().position(slot.w);
                    b.y += s.y.unwrap_or_default().position(slot.h);
                    let anchor = s.anchor.as_deref().unwrap_or("top_left");
                    if anchor.ends_with("right") {
                        b.x -= b.w - 1;
                    }
                    if anchor.starts_with("bottom") {
                        b.y -= b.h - 1;
                    }
                    if anchor == "middle" {
                        b.x -= b.w / 2;
                        b.y -= b.h / 2;
                    }
                }
            }
            widget.bounds = b;
            if widget.kind != Kind::Container {
                continue;
            }
            // Even transparent containers own their padding and gaps for clicks.
            self.paint_order.push(i);
            let inner = b.inset(s.padding);
            let horizontal = match &s.direction {
                Direction::Vertical => false,
                Direction::Horizontal => true,
                Direction::Responsive(f) => match f.call::<String>((inner.w, inner.h)).as_deref() {
                    Ok("horizontal") => true,
                    Ok("vertical") => false,
                    _ => {
                        *warning = Some("Invalid split direction callback, using vertical".into());
                        false
                    }
                },
            };
            let count = widget.children.len() as i64;
            let available = inner.axis(horizontal);
            let space = available - (count - 1) * s.gap;
            if count == 0 || space <= 0 || !inner.visible() {
                continue;
            }
            let widget = &self.widgets[i];
            let s = &widget.style;
            let mut free = space;
            let mut flexible = 0;
            let mut sizes = Vec::with_capacity(widget.children.len());
            for &index in &widget.children {
                let child = &self.widgets[index];
                let (main, cross) = if horizontal {
                    (child.measure_width(Some(s), inner), None)
                } else {
                    let width = child
                        .style
                        .width
                        .map(|width| width.resolve(inner.w))
                        .unwrap_or(inner.w)
                        .min(inner.w);
                    (child.measure_height(Some(s), inner, width), Some(width))
                };
                if let Some(length) = main {
                    free = (free - length).max(0);
                } else {
                    flexible += 1;
                }
                sizes.push((index, main, cross));
            }
            let mut offset = 0;
            for (index, main, cross) in sizes {
                if offset >= available {
                    break;
                }
                let length = main
                    .unwrap_or_else(|| {
                        let share = free / flexible + i64::from(free % flexible != 0);
                        flexible -= 1;
                        free -= share;
                        share
                    })
                    .min(available - offset);
                let mut child = inner.slice(horizontal, offset, length);
                if horizontal {
                    child.h = self.widgets[index]
                        .measure_height(Some(s), inner, length)
                        .unwrap_or(inner.h)
                        .min(inner.h);
                } else {
                    child.w = cross.unwrap_or(inner.w).min(inner.w);
                }
                stack.push((index, child));
                offset += length + s.gap;
            }
        }

        // All container backgrounds sit behind all controls. Keep the original
        // insertion order across both absolute and container-managed controls,
        // even when a Lua constructor created its children before their parent.
        for (i, widget) in self.widgets.iter().enumerate() {
            if widget.kind != Kind::Container && widget.bounds.visible() {
                self.paint_order.push(i);
            }
        }
    }
}

// Call Lua outside the render borrow so handlers can safely update widgets.
pub fn notify_resize(owner: &AnyUserData) {
    let mut callbacks = Vec::new();
    for p in &mut crate::ged!(mut owner).splits.list {
        let area = p.area.get();
        if let Some((w, h, callback)) = &mut p.resize
            && (*w, *h) != (area.w, area.h)
        {
            (*w, *h) = (area.w, area.h);
            callbacks.push((p.serial, callback.clone(), (*w, *h)));
        }
    }
    for (id, callback, size) in callbacks {
        if crate::ged!(owner).splits.list.iter().any(|p| p.serial == id) {
            let result = callback.call::<()>(size);
            crate::handle_lua_error("split resize", result, &mut crate::ged!(mut owner).feedback);
        }
    }
}

impl Splits {
    // Publish every split's dimensions before Lua direction callbacks run.
    // A hidden split takes no space, so later splits can still fit.
    fn arrange(&mut self, size: Size, min: Size) -> Rect {
        self.screen = Some(size);
        let full = self.fullscreen();
        let mut rest = Rect::from(size);
        for split in &mut self.list {
            let frame = if full && split.edge.is_some() {
                None
            } else {
                split.allocate(rest, min).ok()
            };
            let (area, bar, next) = frame.unwrap_or((Rect::default(), Rect::default(), rest));
            split.area.set(area);
            split.separator = bar;
            rest = next;
        }
        if full { Rect::default() } else { rest }
    }

    pub fn fullscreen(&self) -> bool {
        self.list.last().is_some_and(|p| p.edge.is_none())
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    // With no document left, give the remaining plugin the whole workspace.
    pub fn promote_last(&mut self) {
        self.list.retain(|p| !p.close_on_empty);
        self.active = None;
        if let Some(p) = self.list.last_mut() {
            p.edge = None;
            self.active = Some(p.serial);
        }
    }

    fn close(&mut self, id: u64) {
        self.list.retain(|p| p.serial != id);
        if self.active == Some(id) {
            self.active = None;
        }
    }

    pub fn focus_editor(&mut self) {
        self.active = None;
    }

    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    pub fn cursor(&self) -> Option<Loc> {
        self.cursor
    }
}

impl Editor {
    // Lua close and Ctrl+Q must agree on when the last visible view is gone.
    fn close_split(&mut self, id: u64) {
        self.splits.close(id);
        if self.files.len() == 0 {
            self.splits.promote_last();
            self.active = !self.splits.is_empty();
        }
        if let Some(size) = self.splits.screen {
            self.render_cache.editor_area = self.splits.arrange(size, self.split_minimum());
        }
    }

    fn split_minimum(&self) -> Size {
        self.files
            .minimum(&config!(self.config, line_numbers), self.push_down + 1)
    }

    pub fn split_frame(&mut self, size: Size) {
        let minimum = self.split_minimum();
        let rest = self.splits.arrange(size, minimum);
        self.render_cache.editor_area = rest;
        let full = self.splits.fullscreen();
        self.render_cache.span.clear();
        if !full && (rest.w < minimum.w as i64 || rest.h < minimum.h as i64) && self.files.get_raw(&self.ptr).is_some() {
            // When panes cannot fit, keep the edit target visible.
            self.render_cache.span.push((self.ptr.clone(), rest));
        } else if !full {
            self.files.span(
                rest,
                &config!(self.config, line_numbers),
                self.push_down + 1,
                &mut Vec::new(),
                &mut self.render_cache.span,
            );
        }
        self.splits.cursor = None;
        let mut warning = None;
        let mut conflicts = Vec::new();
        for p in &mut self.splits.list {
            if p.area.get().visible() {
                p.layout(&mut warning, &mut conflicts);
            } else {
                if full && p.edge.is_some() {
                    continue;
                }
                if !full && self.splits.active == Some(p.serial) {
                    self.splits.active = None;
                }
                warning = Some(format!("Resize to show split {}", p.id));
            }
        }
        // A resize or direction warning must not swallow a one-time root warning.
        if !conflicts.is_empty() {
            if let Some(message) = warning {
                conflicts.insert(0, message);
            }
            warning = Some(format!(
                "{}. Nest competing containers under one root.",
                conflicts.join(". ")
            ));
        }
        if let Some(message) = warning {
            self.feedback = Feedback::Warning(message);
        } else if matches!(&self.feedback,Feedback::Warning(s) if s.starts_with("Resize to show split "))
        {
            self.feedback = Feedback::None;
        }
    }

    /// Follow the top row horizontally or the left column vertically. Comparing
    /// edges skips separators without scanning and sorting each intervening row.
    pub fn navigate_split(&mut self, direction: Edge) {
        if self.splits.fullscreen() {
            return;
        }
        #[derive(Clone, Copy, PartialEq)]
        enum Target<'a> {
            File(&'a Vec<usize>),
            Plugin(u64),
        }
        // Navigate the normal layout even when only the focused pane fits.
        let mut layout = Vec::new();
        let span = if self.render_cache.span.len() == 1 && self.files.n_atoms() > 1 {
            self.files.span(Rect::from(self.split_minimum()), &config!(self.config, line_numbers),
                self.push_down + 1, &mut Vec::new(), &mut layout);
            &layout
        } else {
            &self.render_cache.span
        };
        let files = span
            .iter()
            .map(|(path, area)| (Target::File(path), *area));
        let plugins = self.splits.list.iter().filter_map(|p| {
            let b = p.area.get();
            b.visible().then_some((Target::Plugin(p.serial), b))
        });
        let views = files.chain(plugins);
        let current = self
            .splits
            .active
            .map_or(Target::File(&self.ptr), Target::Plugin);
        let Some((_, from)) = views.clone().find(|v| v.0 == current) else {
            return;
        };
        let nearest = views
            .filter_map(|(target, to)| {
                let same_row = to.y <= from.y && from.y < to.y + to.h;
                let same_col = to.x <= from.x && from.x < to.x + to.w;
                let gap = match direction {
                    Edge::Left if same_row => from.x - to.x - to.w,
                    Edge::Right if same_row => to.x - from.x - from.w,
                    Edge::Up if same_col => from.y - to.y - to.h,
                    Edge::Down if same_col => to.y - from.y - from.h,
                    _ => return None,
                };
                (gap >= 0).then_some((gap, target))
            })
            .min_by_key(|v| v.0);

        match nearest {
            None => return,
            Some((_, Target::Plugin(id))) => self.splits.active = Some(id),
            Some((_, Target::File(path))) => {
                let path = path.clone();
                self.splits.active = None;
                self.ptr = path;
                self.update_cwd();
            }
        }
        self.needs_rerender = true;
    }
}
