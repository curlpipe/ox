use super::*;
use crossterm::event::{
    Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind as Mouse,
};

#[derive(Default)]
pub struct FocusChange {
    reason: &'static str,
    unfocus: Option<Function>,
    focus: Option<(u64, usize, Function)>,
}

impl Split {
    pub fn set_focus(&mut self, next: Option<usize>, reason: &'static str) -> FocusChange {
        if next == self.focus {
            return FocusChange::default();
        }
        let previous = std::mem::replace(&mut self.focus, next);
        FocusChange {
            reason,
            unfocus: previous.and_then(|i| self.widgets[i].events.get("unfocus").cloned()),
            focus: next.and_then(|i| {
                self.widgets[i]
                    .events
                    .get("focus")
                    .map(|f| (self.serial, i, f.clone()))
            }),
        }
    }
}

impl FocusChange {
    pub fn notify(self, owner: &AnyUserData) -> Result<()> {
        if let Some(unfocus) = self.unfocus {
            unfocus.call::<()>(self.reason)?;
        }
        if let Some((id, i, focus)) = self.focus {
            // An unfocus handler can redirect focus or close the split.
            let current = owner
                .borrow::<Editor>()?
                .splits
                .list
                .iter()
                .any(|split| split.serial == id && split.focus == Some(i));
            if current {
                focus.call::<()>(self.reason)?;
            }
        }
        Ok(())
    }
}

enum Action {
    Pass,
    Close(u64),
    Handled,
    Key(Function),
    Change(Function, String),
    Pointer(Function, i64, i64),
}

/// Release the editor borrow before entering a plugin callback.
pub fn route(owner: &AnyUserData, event: &Event) -> bool {
    let mut change = FocusChange::default();
    let action = {
        let Ok(mut editor) = owner.borrow_mut::<Editor>() else {
            return false;
        };
        if editor.splits.list.is_empty() {
            return false;
        }
        let action = editor.splits.dispatch(event, &mut change);
        let redraw = match event {
            Event::Mouse(mouse) => {
                matches!(mouse.kind, Mouse::Down(_)) || matches!(action, Action::Pointer(..))
            }
            _ => !matches!(action, Action::Pass),
        };
        if redraw {
            editor.needs_rerender = true;
            if !matches!(event, Event::Mouse(_)) {
                editor.feedback = Feedback::None;
            }
        }
        action
    };
    if let Err(err) = change.notify(owner) {
        crate::handle_lua_error(
            "split focus",
            Err(err),
            &mut crate::ged!(mut owner).feedback,
        );
        return true;
    }
    let result = match action {
        Action::Pass => return false,
        Action::Close(id) => {
            crate::ged!(mut owner).close_split(id);
            return true;
        }
        Action::Handled => return true,
        Action::Change(f, s) => f.call::<()>(s),
        Action::Pointer(f, x, y) => f.call::<()>((x, y)),
        Action::Key(f) => f.call::<()>(()),
    };
    if let Err(err) = result {
        crate::handle_lua_error("split", Err(err), &mut crate::ged!(mut owner).feedback);
    }
    true
}

impl Splits {
    fn dispatch(&mut self, event: &Event, change: &mut FocusChange) -> Action {
        if let Event::Mouse(mouse) = event {
            return self.pointer(*mouse, change);
        }
        let Some(id) = self.active else {
            return Action::Pass;
        };
        let Some(p) = self.list.iter_mut().find(|p| p.serial == id) else {
            return Action::Pass;
        };
        let key = match event {
            Event::Key(key) => Some(crate::key_to_string(key.modifiers, key.code)),
            Event::Paste(_) => None,
            _ => return Action::Pass,
        };
        match key.as_deref() {
            Some(
                "ctrl_k" | "ctrl_alt_up" | "ctrl_alt_down" | "ctrl_alt_left" | "ctrl_alt_right",
            ) => return Action::Pass,
            Some("ctrl_q") => return Action::Close(id),
            // Keep a collapsed full-screen view closable without editing hidden fields.
            _ if !p.area.get().visible() => return Action::Handled,
            Some("tab" | "shift_tab" | "shift_backtab" | "backtab") => {
                let backwards = key.as_deref() != Some("tab");
                let area = p.area.get();
                let mut visible = p
                    .widgets
                    .iter()
                    .enumerate()
                    .filter(|(_, w)| w.focusable() && w.bounds.intersect(area).visible())
                    .map(|(i, _)| i);
                // Cycle directly through the creation order, without a temporary list.
                let next = if backwards {
                    visible
                        .clone()
                        .rfind(|&i| i < p.focus.unwrap_or(0))
                        .or_else(|| visible.next_back())
                } else {
                    visible
                        .clone()
                        .find(|&i| Some(i) > p.focus)
                        .or_else(|| visible.next())
                };
                *change = p.set_focus(next, if backwards { "shift_tab" } else { "tab" });
                return Action::Handled;
            }
            _ => (),
        }
        let focused = p.focus.map(|i| &mut p.widgets[i]);
        if let Some(key) = key {
            let local = focused.as_ref().and_then(|w| w.keys.get(&key));
            if let Some(f) = local.or_else(|| p.keys.get(&key)) {
                return Action::Key(f.clone());
            }
        }
        match focused {
            Some(w) if w.kind == Kind::Input => w.edit(event),
            _ => Action::Handled,
        }
    }

    fn pointer(&mut self, mouse: MouseEvent, change: &mut FocusChange) -> Action {
        let (x, y) = (i64::from(mouse.column), i64::from(mouse.row));
        let Some(p) = self.list.iter_mut().find(|p| p.area.get().contains(x, y)) else {
            if self.fullscreen() || self.list.iter().any(|p| p.separator.contains(x, y)) {
                return Action::Handled;
            }
            if matches!(mouse.kind, Mouse::Down(_)) {
                self.active = None;
            }
            return Action::Pass;
        };
        if matches!(mouse.kind, Mouse::Down(_)) {
            self.active = Some(p.serial);
        }
        let name = match mouse.kind {
            Mouse::Down(MouseButton::Left) => "click",
            Mouse::Down(MouseButton::Right) => "right_click",
            Mouse::Down(MouseButton::Middle) => "middle_click",
            Mouse::ScrollUp => "scroll_up",
            Mouse::ScrollDown => "scroll_down",
            Mouse::Moved => "mouse_move",
            _ => return Action::Handled,
        };
        // Walk the same layers the renderer used. A later-created container
        // must never steal clicks from an absolute control over its padding.
        let Some(&i) = p
            .paint_order
            .iter()
            .rev()
            .find(|&&i| p.widgets[i].bounds.contains(x, y))
        else {
            return Action::Handled;
        };
        if name == "click" && p.widgets[i].focusable() {
            *change = p.set_focus(Some(i), "click");
        }
        let w = &mut p.widgets[i];
        let local = x - w.bounds.x;
        if name == "click" && w.kind == Kind::Input {
            let mut col = w.scroll.get() + (local - w.style.rim()).max(0) as usize;
            w.caret = w.text.len();
            for (offset, g) in w.text.grapheme_indices(true) {
                if col < g.width() {
                    w.caret = offset;
                    break;
                }
                col -= g.width();
            }
        }
        match w.events.get(name) {
            Some(f) => Action::Pointer(f.clone(), local, y - w.bounds.y),
            None => Action::Handled,
        }
    }
}

impl Widget {
    fn edit(&mut self, event: &Event) -> Action {
        let mut range = self.caret..self.caret;
        let mut insert = String::new();
        if let Event::Paste(s) = event {
            if s.len() > MAX_BYTES {
                return Action::Handled;
            }
            insert = clean(s, false);
        } else if let Event::Key(k) = event {
            if !(k.modifiers - KeyModifiers::SHIFT).is_empty() {
                return Action::Handled;
            }
            let prev = || {
                self.text[..self.caret]
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(i, _)| i)
            };
            let next = || {
                self.caret
                    + self.text[self.caret..]
                        .graphemes(true)
                        .next()
                        .map_or(0, str::len)
            };
            match k.code {
                KeyCode::Left => self.caret = prev(),
                KeyCode::Right => self.caret = next(),
                KeyCode::Home => self.caret = 0,
                KeyCode::End => self.caret = self.text.len(),
                KeyCode::Backspace => range.start = prev(),
                KeyCode::Delete => range.end = next(),
                KeyCode::Char(c) if !c.is_control() => insert.push(c),
                _ => return Action::Handled,
            }
        }
        if (range.is_empty() && insert.is_empty())
            || self.text.len() - range.len() + insert.len() > MAX_BYTES
        {
            return Action::Handled;
        }
        let at = range.start + insert.len();
        self.text.replace_range(range, &insert);
        // Adjacent clusters may have merged across the edit.
        self.caret = self
            .text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .find(|&i| i >= at)
            .unwrap_or(self.text.len());
        match self.events.get("change") {
            Some(f) => Action::Change(f.clone(), self.text.clone()),
            None => Action::Handled,
        }
    }
}
