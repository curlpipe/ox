use super::*;
use crate::config::Color as OxColor;
use mlua::{Table, UserData, UserDataMethods, Value, Variadic};

pub struct Ui;
// Dimensions remain readable while the editor is borrowed for rendering.
#[derive(Clone)]
struct Handle(u64, std::rc::Weak<BoundsCell<Rect>>);
struct Element(Handle, usize);

fn editor(lua: &Lua) -> Result<AnyUserData> {
    lua.globals().get("editor")
}

fn string(value: &Value) -> Result<String> {
    if let Value::String(s) = value {
        if s.as_bytes().len() <= MAX_BYTES {
            return Ok(s.to_str()?.to_string());
        }
    }
    Err(Error::runtime("expected a UTF-8 string of at most 1 MiB"))
}

fn choice(v: &Value, allowed: &[&str]) -> Result<String> {
    let s = string(v)?;
    if allowed.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(Error::runtime(format!("expected one of {allowed:?}")))
    }
}

fn dimension(v: &Value, min: i64) -> Result<i64> {
    match v {
        Value::Integer(n) if (min..=i64::from(i32::MAX)).contains(n) => Ok(*n),
        _ => Err(Error::runtime(format!(
            "expected an integer in {min}..={}",
            i32::MAX
        ))),
    }
}

fn length(v: &Value, min: i64) -> Result<Length> {
    if let Value::String(_) = v {
        let s = string(v)?;
        if let Some(number) = s.strip_suffix('%')
            && let Ok(percent) = number.parse::<f64>()
            && (percent > 0.0 || (min == 0 && percent == 0.0))
            && percent <= 100.0
        {
            return Ok(Length::Percent(percent));
        }
        return Err(Error::runtime(if min == 0 {
            "expected a position from 0% to 100%"
        } else {
            "expected a percentage greater than 0% and at most 100%"
        }));
    }
    dimension(v, min).map(Length::Cells)
}

impl Theme {
    // Resolve the cascade once. Retain no references to mutable Lua option tables.
    fn parse(options: Option<Table>) -> Result<Self> {
        let Some(options) = options else {
            return Ok(Self::default());
        };
        let mut theme = Self::default();
        for pair in options.pairs::<Value, Value>() {
            let (key, value) = pair?;
            let key = string(&key)?;
            match key.as_str() {
                "text" | "input" | "container" | "placeholder_fg" => (),
                "padding" | "gap" | "row_height" | "column_width" | "direction" => {
                    theme.container.set(Kind::Container, true, &key, value)?
                }
                "width" | "height" | "fg" | "bg" | "focus_fg" | "focus_bg" | "border"
                | "border_fg" | "border_bg" => theme.text.set(Kind::Text, true, &key, value)?,
                _ => return Err(Error::runtime("invalid split theme property")),
            }
        }
        // Apply per-kind overrides last, independent of Lua's iteration order.
        theme.background = theme.text.bg;
        theme.input = theme.text.clone();
        theme.input.placeholder_fg = options
            .raw_get::<Option<Value>>("placeholder_fg")?
            .map(OxColor::widget)
            .transpose()?;
        for (key, kind, style) in [
            ("text", Kind::Text, &mut theme.text),
            ("input", Kind::Input, &mut theme.input),
            ("container", Kind::Container, &mut theme.container),
        ] {
            if let Some(settings) = options.raw_get::<Option<Table>>(key)? {
                style.update(settings, kind, true)?;
            }
        }
        Ok(theme)
    }
}

// Validate the entire mapping before replacing a binding.
fn bind_keys(
    keys: &mut HashMap<String, Function>,
    key: Value,
    callback: Option<Function>,
) -> Result<()> {
    bind(keys, key, callback, |value| {
        let name = string(&value)?;
        match name.as_str() {
            "" => Err(Error::runtime("empty key")),
            "space" => Ok(" ".into()),
            "ctrl_space" => Ok("ctrl_ ".into()),
            _ => Ok(name),
        }
    })
}

fn bind(
    keys: &mut HashMap<String, Function>,
    key: Value,
    callback: Option<Function>,
    normalize: impl Fn(Value) -> Result<String>,
) -> Result<()> {
    match key {
        Value::Table(map) if callback.is_none() => {
            let mut updates = HashMap::new();
            for item in map.pairs::<Value, Function>() {
                let (key, f) = item?;
                if updates.insert(normalize(key)?, f).is_some() {
                    return Err(Error::runtime("duplicate key binding"));
                }
            }
            keys.extend(updates);
        }
        _ => {
            let key = normalize(key)?;
            if let Some(f) = callback {
                keys.insert(key, f);
            } else {
                keys.remove(&key);
            }
        }
    }
    Ok(())
}

impl UserData for Ui {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        // A configuration reload replaces Lua variables but keeps live splits.
        m.add_method("get", |lua, _, id: String| {
            let owner = editor(lua)?;
            let e = owner.borrow::<Editor>()?;
            Ok(e.splits.list.iter().find(|p| p.id == id).map(Handle::new))
        });
        m.add_method("open", |lua, _, options: Table| {
            for item in options.clone().pairs::<Value, Value>() {
                choice(
                    &item?.0,
                    &[
                        "id",
                        "open_to",
                        "size",
                        "close_on_empty",
                        "min_width",
                        "min_height",
                        "bg",
                        "theme",
                    ],
                )?;
            }
            let id = string(&options.raw_get("id")?)?;
            let name = string(&options.raw_get("open_to")?)?;
            let (edge, size) = if name == "full" {
                if !options.raw_get::<Value>("size")?.is_nil() {
                    return Err(Error::runtime("omit size for a full-screen split"));
                }
                (None, Length::Percent(100.0))
            } else {
                let (_, edge) = Edge::ALL
                    .into_iter()
                    .find(|(key, _)| *key == name)
                    .ok_or_else(|| Error::runtime("expected left, right, up, down or full"))?;
                (Some(edge), length(&options.raw_get("size")?, 1)?)
            };
            let min_w = dimension(&options.raw_get("min_width")?, 1)?;
            let min_h = dimension(&options.raw_get("min_height")?, 1)?;
            let theme = Theme::parse(options.raw_get("theme")?)?;
            let bg = options
                .raw_get::<Option<Value>>("bg")?
                .map(OxColor::widget)
                .transpose()?;
            let owner = editor(lua)?;
            let mut e = owner.borrow_mut::<Editor>()?;
            if id.chars().any(char::is_control)
                || id.is_empty()
                || e.splits.list.iter().any(|p| p.id == id)
            {
                return Err(Error::runtime("expected a unique nonempty split id"));
            }
            if e.splits.fullscreen() {
                return Err(Error::runtime("close the full-screen split first"));
            }
            let screen = match e.splits.screen {
                Some(size) => size,
                None => crate::ui::size().map_err(|err| Error::runtime(err.to_string()))?,
            };
            let min = e.split_minimum();
            let serial = e.splits.next;
            let mut p = Split {
                id,
                serial,
                edge,
                size,
                close_on_empty: match options.raw_get("close_on_empty")? {
                    Value::Nil => false,
                    Value::Boolean(value) => value,
                    _ => return Err(Error::runtime("close_on_empty must be a boolean")),
                },
                min_w,
                min_h,
                bg: bg.or(theme.background),
                theme,
                ..Split::default()
            };
            // Validate before touching published dimensions. The cache is also
            // updated on open/close so several opens in one Lua call compose.
            let full = p.edge.is_none();
            let available = if full || e.splits.is_empty() {
                Rect::from(screen)
            } else {
                e.render_cache.editor_area
            };
            let (area, separator, remaining) = p.allocate(available, min)?;
            if full {
                for other in &mut e.splits.list {
                    other.area.set(Rect::default());
                    other.separator = Rect::default();
                }
            }
            e.render_cache.editor_area = remaining;
            p.area.set(area);
            p.separator = separator;
            let handle = Handle::new(&p);
            e.splits.screen = Some(screen);
            e.splits.next += 1;
            e.splits.list.push(p);
            e.splits.active = Some(serial);
            e.active = true;
            e.needs_rerender = true;
            Ok(handle)
        });
    }
}

impl Handle {
    fn new(split: &Split) -> Self {
        Self(split.serial, Rc::downgrade(&split.area))
    }

    fn area(&self) -> Result<Rect> {
        self.1
            .upgrade()
            .map(|a| a.get())
            .ok_or_else(|| Error::runtime("closed split"))
    }

    fn with<T>(
        &self,
        lua: &Lua,
        dirty: bool,
        f: impl FnOnce(&mut Split) -> Result<T>,
    ) -> Result<T> {
        let owner = editor(lua)?;
        let mut e = owner.borrow_mut::<Editor>()?;
        let p = e
            .splits
            .list
            .iter_mut()
            .find(|p| p.serial == self.0)
            .ok_or_else(|| Error::runtime("closed split"))?;
        let result = f(p)?;
        e.needs_rerender |= dirty;
        Ok(result)
    }
    
    // Validate the complete constructor before attaching any child.
    fn options(
        &self,
        split: &Split,
        kind: Kind,
        table: Table,
        style: &mut Style,
    ) -> Result<(String, Vec<usize>)> {
        let mut text = String::new();
        let mut count = 0;
        for pair in table.pairs::<Value, Value>() {
            let (key, value) = pair?;
            if kind == Kind::Container && matches!(key, Value::Integer(_)) {
                count += 1;
                continue;
            }
            let key = string(&key)?;
            if key == "text" && kind != Kind::Container {
                text = clean(&string(&value)?, kind == Kind::Text);
            } else {
                style.set(kind, false, &key, value)?;
            }
        }
        // Reading exactly 1..=count rejects holes and nonpositive indices
        // without sorting keys or allocating based on a user-provided index.
        let mut children = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for i in 1..=count {
            let index = self.index(table.raw_get(i)?)?;
            let widget = &split.widgets[index];
            if widget.nested || widget.style.placed() || !seen.insert(index) {
                return Err(Error::runtime("expected a unique, unplaced child widget"));
            }
            children.push(index);
        }
        Ok((text, children))
    }

    fn index(&self, handle: AnyUserData) -> Result<usize> {
        let child = handle.borrow::<Element>()?;
        if child.0.0 != self.0 {
            return Err(Error::runtime("widget belongs to another split"));
        }
        Ok(child.1)
    }
}

impl UserData for Handle {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("is_open", |_, h, ()| Ok(h.1.upgrade().is_some()));
        m.add_method("on_resize", |lua, h, f: Option<Function>| {
            h.with(lua, false, |p| {
                let area = p.area.get();
                p.resize = f.map(|f| (area.w, area.h, f));
                Ok(())
            })
        });
        m.add_method("width", |_, h, ()| Ok(h.area()?.w));
        m.add_method("height", |_, h, ()| Ok(h.area()?.h));
        m.add_method("close", |lua, h, ()| {
            h.with(lua, true, |_| Ok(()))?;
            let owner = editor(lua)?;
            let mut e = owner.borrow_mut::<Editor>()?;
            e.close_split(h.0);
            Ok(())
        });
        m.add_method("focus", |lua, h, args: Variadic<Value>| {
            if args.is_empty() {
                return h.with(lua, false, |p| {
                    Ok(p.focus.map(|i| p.widgets[i].handle.clone()))
                });
            }
            let change = h.with(lua, true, |p| {
                let next = match args.as_slice() {
                    [Value::Nil] => None,
                    [Value::UserData(ud)] => {
                        let i = h.index(ud.clone())?;
                        if !p.widgets[i].focusable() {
                            return Err(Error::runtime("expected an input or focusable text"));
                        }
                        Some(i)
                    }
                    _ => return Err(Error::runtime("expected a focusable widget or nil")),
                };
                Ok(p.set_focus(next, "programmatic"))
            })?;
            change.notify(&editor(lua)?)?;
            Ok(None)
        });
        m.add_method("on_key", |lua, h, (key, f): (Value, Option<Function>)| {
            h.with(lua, false, |p| bind_keys(&mut p.keys, key, f))
        });
        for (name, kind) in [
            ("container", Kind::Container),
            ("input", Kind::Input),
            ("text", Kind::Text),
        ] {
            m.add_method(name, move |lua, h, opts: Value| {
                h.with(lua, true, |p| {
                    if p.widgets.len() >= MAX_ELEMENTS {
                        return Err(Error::runtime("split element limit reached"));
                    }
                    let mut style = p.theme.style(kind).clone();
                    let (text, children) = match opts {
                        Value::String(_) if kind == Kind::Text => {
                            (clean(&string(&opts)?, true), Vec::new())
                        }
                        Value::Table(t) => h.options(p, kind, t, &mut style)?,
                        _ => return Err(Error::runtime("expected widget options")),
                    };
                    let index = p.widgets.len();
                    let handle = lua.create_userdata(Element(h.clone(), index))?;
                    for child in &children {
                        p.widgets[*child].nested = true;
                    }
                    p.widgets.push(Widget {
                        kind,
                        style,
                        caret: text.len(),
                        text,
                        handle: handle.clone(),
                        nested: false,
                        children,
                        events: HashMap::new(),
                        keys: HashMap::new(),
                        bounds: Rect::default(),
                        scroll: Default::default(),
                    });
                    Ok(handle)
                })
            });
        }
    }
}

impl Style {
    fn update(&mut self, opts: Table, kind: Kind, nested: bool) -> Result<()> {
        for item in opts.pairs::<Value, Value>() {
            let (key, value) = item?;
            self.set(kind, nested, &string(&key)?, value)?;
        }
        Ok(())
    }

    fn set(&mut self, kind: Kind, nested: bool, key: &str, v: Value) -> Result<()> {
        let container = kind == Kind::Container;
        match key {
            "padding" if container => self.padding = dimension(&v, 0)?,
            "gap" if container => self.gap = dimension(&v, 0)?,
            "row_height" if container => self.row_height = Some(length(&v, 1)?),
            "column_width" if container => self.column_width = Some(length(&v, 1)?),
            "overflow" if kind == Kind::Text => {
                self.wrap = choice(&v, &["truncate", "wrap"])? == "wrap";
            }
            "focusable" if kind == Kind::Text => {
                let Value::Boolean(enabled) = v else {
                    return Err(Error::runtime("focusable must be a boolean"));
                };
                self.focusable = enabled;
            }
            "direction" if container => {
                self.direction = match v {
                    Value::Function(f) => Direction::Responsive(f),
                    _ if choice(&v, &["horizontal", "vertical"])? == "horizontal" => {
                        Direction::Horizontal
                    }
                    _ => Direction::Vertical,
                };
            }
            "placeholder_fg" if kind == Kind::Input => {
                self.placeholder_fg = Some(OxColor::widget(v)?)
            }
            "placeholder" if kind == Kind::Input => self.placeholder = clean(&string(&v)?, false),
            "x" if !container && !nested => self.x = Some(length(&v, 0)?),
            "y" if !container && !nested => self.y = Some(length(&v, 0)?),
            "anchor" if !container && !nested => {
                self.anchor = Some(choice(
                    &v,
                    &[
                        "top_left",
                        "top_right",
                        "bottom_left",
                        "bottom_right",
                        "middle",
                    ],
                )?)
            }
            "width" => self.width = Some(length(&v, 1)?),
            "height" => self.height = Some(length(&v, 1)?),
            "border" if !container => {
                self.border = choice(&v, &["none", "ascii", "pipe", "colour"])?
            }
            "focus_fg" if !container => self.focus_fg = Some(OxColor::widget(v)?),
            "focus_bg" if !container => self.focus_bg = Some(OxColor::widget(v)?),
            "focus_text" if kind == Kind::Text => self.focus_text = Some(clean(&string(&v)?, true)),
            "fg" if !container => self.fg = Some(OxColor::widget(v)?),
            "bg" => self.bg = Some(OxColor::widget(v)?),
            "border_fg" if !container => self.border_fg = Some(OxColor::widget(v)?),
            "border_bg" if !container => self.border_bg = Some(OxColor::widget(v)?),
            _ => return Err(Error::runtime(format!("invalid widget option {key}"))),
        }
        Ok(())
    }
}

impl Widget {
    fn input(&self) -> Result<()> {
        if self.kind != Kind::Input {
            return Err(Error::runtime("expected input"));
        }
        Ok(())
    }
}

impl Element {
    fn with<T>(
        &self,
        lua: &Lua,
        dirty: bool,
        f: impl FnOnce(&mut Widget) -> Result<T>,
    ) -> Result<T> {
        self.0.with(lua, dirty, |p| f(&mut p.widgets[self.1]))
    }
}

impl UserData for Element {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("set_style", |lua, h, opts: Table| {
            let change = h.0.with(lua, true, |p| {
                let w = &mut p.widgets[h.1];
                let mut style = w.style.clone();
                style.update(opts, w.kind, w.nested)?;
                w.style = style;
                Ok(if !w.focusable() && p.focus == Some(h.1) {
                    p.set_focus(None, "disabled")
                } else {
                    Default::default()
                })
            })?;
            change.notify(&editor(lua)?)
        });
        m.add_method("value", |lua, h, ()| {
            h.with(lua, false, |w| {
                w.input()?;
                Ok(w.text.clone())
            })
        });
        m.add_method("set_text", |lua, h, v: Value| {
            h.with(lua, true, |w| {
                if w.kind != Kind::Text {
                    return Err(Error::runtime("expected text widget"));
                }
                w.text = clean(&string(&v)?, true);
                Ok(())
            })
        });
        m.add_method("set_value", |lua, h, v: Value| {
            let value = clean(&string(&v)?, false);
            let callback = h.with(lua, true, |w| {
                w.input()?;
                let changed = w.text != value;
                w.text.clone_from(&value);
                w.caret = value.len();
                Ok(if changed {
                    w.events.get("change").cloned()
                } else {
                    None
                })
            })?;
            if let Some(f) = callback {
                f.call::<()>(value)?;
            }
            Ok(())
        });
        m.add_method("on", |lua, h, (event, f): (Value, Option<Function>)| {
            h.with(lua, false, |w| {
                let kind = w.kind;
                bind(&mut w.events, event, f, |name| {
                    let event = choice(
                        &name,
                        &[
                            "click",
                            "right_click",
                            "middle_click",
                            "scroll_up",
                            "scroll_down",
                            "mouse_move",
                            "change",
                            "focus",
                            "unfocus",
                        ],
                    )?;
                    if event == "change" && kind != Kind::Input {
                        return Err(Error::runtime("expected input"));
                    }
                    if matches!(event.as_str(), "focus" | "unfocus") && kind == Kind::Container {
                        return Err(Error::runtime("containers cannot receive focus"));
                    }
                    Ok(event)
                })
            })
        });
        m.add_method("on_key", |lua, h, (key, f): (Value, Option<Function>)| {
            h.with(lua, false, |w| {
                if w.kind == Kind::Container {
                    return Err(Error::runtime("containers cannot receive keys"));
                }
                bind_keys(&mut w.keys, key, f)
            })
        });
    }
}
