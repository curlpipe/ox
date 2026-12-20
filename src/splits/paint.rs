use super::*;
use crossterm::style::{SetBackgroundColor as Bg, SetForegroundColor as Fg};
use std::fmt::Write;

#[derive(Clone)]
struct Cell<'a> {
    glyph: &'a str,
    fg: Color,
    bg: Color,
    // Every cell of a wide glyph points to the same run.
    start: usize,
    end: usize,
}

struct Canvas<'a> {
    area: Rect,
    cells: Vec<Cell<'a>>,
    fg: Color,
}

impl<'a> Canvas<'a> {
    fn new(area: Rect, fg: Color, bg: Color) -> Self {
        let cells = vec![
            Cell {
                glyph: " ",
                fg,
                bg,
                start: 0,
                end: 0
            };
            (area.w * area.h) as usize
        ];
        Self { area, cells, fg }
    }

    fn put(&mut self, x: i64, y: i64, glyph: &'a str, width: i64, fg: Color, bg: Option<Color>) {
        let visible = self.area.intersect(Rect {
            x,
            y,
            w: width,
            h: 1,
        });
        if !visible.visible() {
            return;
        }
        let start = ((y - self.area.y) * self.area.w + visible.x - self.area.x) as usize;
        let end = start + visible.w as usize;
        // A single-cell overwrite may also erase the other half of a glyph.
        // Only intact, multi-column glyphs need a continuation range.
        let wide = width > 1 && width == visible.w;
        for i in start..end {
            let old = self.cells[i].start..self.cells[i].end;
            for c in &mut self.cells[old] {
                c.glyph = " ";
                c.start = 0;
                c.end = 0;
            }
            let cell = &mut self.cells[i];
            cell.glyph = if visible.w < width {
                " "
            } else if i == start {
                glyph
            } else {
                ""
            };
            cell.fg = fg;
            cell.bg = bg.unwrap_or(cell.bg);
            if wide {
                cell.start = start;
                cell.end = end;
            }
        }
    }

    fn paint(&mut self, w: &'a Widget, focused: bool) -> Option<Loc> {
        let b = w.bounds;
        let clip = b.intersect(self.area);
        if !clip.visible() {
            return None;
        }
        // Container backgrounds are the first layer. No glyphs exist yet,
        // so a row slice can be tinted without touching wide continuations.
        if w.kind == Kind::Container {
            if let Some(bg) = w.style.bg {
                for y in clip.y..clip.y + clip.h {
                    let start = ((y - self.area.y) * self.area.w + clip.x - self.area.x) as usize;
                    for cell in &mut self.cells[start..start + clip.w as usize] {
                        cell.bg = bg;
                    }
                }
            }
            return None;
        }
        let s = &w.style;
        let fg = if focused { s.focus_fg.or(s.fg) } else { s.fg }.unwrap_or(self.fg);
        let bg = if focused { s.focus_bg.or(s.bg) } else { s.bg };
        let border_fg = s.border_fg.unwrap_or(fg);
        let border_bg = if s.border == "colour" {
            Some(s.border_bg.unwrap_or(border_fg))
        } else {
            s.border_bg.or(bg)
        };
        // Index the original box, never the clipped edges. Empty centres let
        // unfilled boxes preserve the contents underneath.
        let border = match s.border.as_str() {
            "ascii" => Some([["+", "-", "+"], ["|", "", "|"], ["+", "-", "+"]]),
            "pipe" => Some([["┌", "─", "┐"], ["│", "", "│"], ["└", "─", "┘"]]),
            "colour" => Some([[" "; 3], [" ", "", " "], [" "; 3]]),
            _ => None,
        };
        let edge = |offset, size| {
            if offset == 0 {
                0
            } else if offset == size - 1 {
                2
            } else {
                1
            }
        };
        if bg.is_some() || border.is_some() {
            for y in clip.y..clip.y + clip.h {
                let row = edge(y - b.y, b.h);
                for x in clip.x..clip.x + clip.w {
                    let glyph = border
                        .as_ref()
                        .map_or("", |grid| grid[row][edge(x - b.x, b.w)]);
                    if !glyph.is_empty() {
                        self.put(x, y, glyph, 1, border_fg, border_bg);
                    } else if bg.is_some() {
                        self.put(x, y, " ", 1, fg, bg);
                    }
                }
            }
        }
        let inner = b.inset(s.rim());
        let visible = inner.intersect(self.area);
        if !visible.visible() {
            return None;
        }
        let mut cursor = None;
        let input = w.kind == Kind::Input;
        if input {
            let caret = w.text[..w.caret].width();
            let columns = (visible.x + visible.w - inner.x) as usize;
            let max_scroll = (w.text.width() + 1).saturating_sub(columns);
            w.scroll.set(
                w.scroll
                    .get()
                    .min(max_scroll)
                    .min(caret)
                    .max((caret + 1).saturating_sub(columns)),
            );
            let x = inner.x + (caret - w.scroll.get()) as i64;
            if focused && visible.contains(x, inner.y) {
                cursor = Some(Loc::at(x as usize, inner.y as usize));
            }
        }
        // Keep the placeholder tint local to the glyphs, including on bordered fields.
        let (text, fg) = if input && w.text.is_empty() {
            (
                &s.placeholder,
                s.placeholder_fg.unwrap_or(Color::AnsiValue(245)),
            )
        } else if focused {
            (s.focus_text.as_ref().unwrap_or(&w.text), fg)
        } else {
            (&w.text, fg)
        };
        for (row, line) in text_rows(text, s.wrap, inner.w).enumerate() {
            let y = inner.y + row as i64;
            if y >= visible.y + visible.h {
                break;
            }
            if y < visible.y {
                continue;
            }
            let ellipsis = !input && !s.wrap && line.width() > inner.w as usize;
            let limit = inner.x + inner.w - i64::from(ellipsis);
            let mut x = inner.x - w.scroll.get() as i64;
            for g in line.graphemes(true) {
                let width = g.width() as i64;
                if width == 0 {
                    continue;
                }
                if x >= limit || x >= visible.x + visible.w {
                    break;
                }
                if x >= inner.x && x + width <= limit {
                    self.put(x, y, g, width, fg, bg);
                } else {
                    for col in x.max(inner.x)..(x + width).min(limit) {
                        self.put(col, y, " ", 1, fg, bg);
                    }
                }
                x += width;
            }
            if ellipsis {
                self.put(limit, y, "…", 1, fg, bg);
            }
        }
        cursor
    }

    fn row(&self, y: usize) -> String {
        let start = (y - self.area.rows().start) * self.area.w as usize;
        let mut out = String::new();
        let mut last = None;
        for cell in &self.cells[start..start + self.area.w as usize] {
            if last != Some((cell.fg, cell.bg)) {
                let _ = write!(out, "{}{}", Fg(cell.fg), Bg(cell.bg));
                last = Some((cell.fg, cell.bg));
            }
            out.push_str(cell.glyph);
        }
        out
    }
}

impl Splits {
    // Document gaps and split bars share a single set of junctions.
    pub fn separator_at(&self, x: usize, y: usize, cache: &crate::editor::RenderCache) -> char {
        let connects = |x: usize, y: usize| {
            if cache.editor_area.contains(x as i64, y as i64) {
                !cache
                    .span
                    .iter()
                    .any(|(_, area)| area.contains(x as i64, y as i64))
            } else {
                self.list
                    .iter()
                    .any(|p| p.separator.contains(x as i64, y as i64))
            }
        };
        let left = x > 0 && connects(x - 1, y);
        let right = connects(x + 1, y);
        let up = y > 0 && connects(x, y - 1);
        let down = connects(x, y + 1);
        match (left, right, up, down) {
            (true, true, true, true) => '┼',
            (true, true, true, false) => '┴',
            (true, true, false, true) => '┬',
            (true, false, true, true) => '┤',
            (false, true, true, true) => '├',
            (false, true, false, true) => '┌',
            (true, false, false, true) => '┐',
            (false, true, true, false) => '└',
            (true, false, true, false) => '┘',
            (false, false, _, _) => '│',
            _ => '─',
        }
    }

    pub fn raster(
        &mut self,
        colors: &crate::config::Colors,
        cache: &crate::editor::RenderCache,
    ) -> crate::Result<Vec<Vec<(usize, String)>>> {
        if self.list.is_empty() {
            return Ok(vec![]);
        }
        let mut rows = vec![vec![]; self.screen.unwrap_or_default().h];
        // A collapsed full-screen view has no underlying document rows.
        if self.fullscreen() && !self.list.last().unwrap().area.get().visible() {
            let blank = format!(
                "{}{}",
                Bg(colors.editor_bg.to_color()?),
                " ".repeat(self.screen.unwrap_or_default().w)
            );
            for row in &mut rows {
                row.push((0, blank.clone()));
            }
            return Ok(rows);
        }
        let fg = colors.editor_fg.to_color()?;
        let bg = colors.editor_bg.to_color()?;
        let split = format!(
            "{}{}",
            Fg(colors.split_fg.to_color()?),
            Bg(colors.split_bg.to_color()?)
        );
        for p in self.list.iter().filter(|p| p.area.get().visible()) {
            let area = p.area.get();
            let mut canvas = Canvas::new(area, fg, p.bg.unwrap_or(bg));
            for &i in &p.paint_order {
                let w = &p.widgets[i];
                let focused = self.active == Some(p.serial) && p.focus == Some(i);
                if let Some(cursor) = canvas.paint(w, focused) {
                    self.cursor = Some(cursor);
                }
            }
            for y in area.rows() {
                rows[y].push((area.left(), canvas.row(y)));
            }
        }
        for p in self.list.iter().filter(|p| p.area.get().visible()) {
            let bar = p.separator;
            for y in bar.rows() {
                let mut line = split.clone();
                for x in bar.left()..bar.right() {
                    line.push(self.separator_at(x, y, cache));
                }
                rows[y].push((bar.left(), line));
            }
        }
        for row in &mut rows {
            row.sort_by_key(|(x, _)| *x);
        }
        Ok(rows)
    }
}
