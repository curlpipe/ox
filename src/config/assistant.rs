//! Startup host for the embedded Lua plugin. A fresh session keeps setup
//! shortcuts, preview documents and theme changes out of the user's editor.
use super::{Colors, PLUGIN_MANAGER, SyntaxHighlighting};
use crate::{Editor, Result, events, ged, splits, ui};
use crossterm::event::Event;
use mlua::{AnyUserData, Function, Lua, ObjectLike, Table};
use std::time::{Duration, Instant};

pub enum Outcome {
    StartEditor,
    Exit,
}

pub fn run(path: &str, existing: Option<&str>) -> Result<Outcome> {
    let lua = Lua::new();
    let owner = prepare(&lua, path)?;
    let session = launch(&lua, existing)?;
    ged!(mut owner).init()?;
    let result = interact(&lua, &owner, &session);
    ged!(mut owner).terminal.end()?;
    result?;
    Ok(if session.get::<bool>("quit")? {
        Outcome::Exit
    } else {
        Outcome::StartEditor
    })
}

fn prepare(lua: &Lua, path: &str) -> Result<AnyUserData> {
    let owner = crate::editor_session(lua)?;
    lua.load(super::PLUGIN_NETWORKING).exec()?;
    // Only load the bundled defaults. Even a broken user config can be replaced.
    let mut editor = ged!(mut owner);
    if let Some(err) = editor.apply_config(path, Some(""), lua) {
        return Err(err.into());
    }
    editor.load_file_types(lua);
    drop(editor);
    lua.load(PLUGIN_MANAGER).exec()?;
    Ok(owner)
}

// Only read-only work runs off-thread. Cancelling a download cannot commit
// a late response because installation stays on the main thread.
fn fetch(lua: &Lua, url: String) -> mlua::Result<Function> {
    background(lua, move || {
        let worker = Lua::new();
        super::setup_worker(&worker)?;
        worker
            .globals()
            .get::<Table>("http")?
            .call_function::<String>("get", url)
    })
}

fn background<T: mlua::IntoLua + Send + 'static>(
    lua: &Lua,
    request: impl FnOnce() -> mlua::Result<T> + Send + 'static,
) -> mlua::Result<Function> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = sender.send(request().map_err(|err| err.to_string()));
        })
        .map_err(mlua::Error::external)?;
    lua.create_function(move |_, ()| match receiver.try_recv() {
        Ok(result) => result.map(Some).map_err(mlua::Error::runtime),
        Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
        Err(err) => Err(mlua::Error::external(err)),
    })
}

fn launch(lua: &Lua, existing: Option<&str>) -> Result<Table> {
    // Some themes (e.g. transparent) override only a handful of colours.
    // Every preview starts with the same defaults as a normal launch.
    let colors = lua.globals().get::<AnyUserData>("colors")?;
    let syntax = lua.globals().get::<AnyUserData>("syntax")?;
    let palette = colors.borrow::<Colors>()?.clone();
    let tokens = syntax.borrow::<SyntaxHighlighting>()?.theme.clone();
    let reset = lua.create_function(move |_, ()| {
        *colors.borrow_mut::<Colors>()? = palette.clone();
        syntax
            .borrow_mut::<SyntaxHighlighting>()?
            .theme
            .clone_from(&tokens);
        Ok(())
    })?;
    // Supply named host services to this private session only.
    let session = lua.create_table()?;
    let start = Instant::now();
    session.set(
        "now",
        lua.create_function(move |_, ()| Ok(start.elapsed().as_secs_f64()))?,
    )?;
    session.set("reset_theme", reset)?;
    session.set("fetch", lua.create_function(fetch)?)?;
    let themes = lua.create_table()?;
    let mut names = Vec::new();
    for (name, source) in [
        ("default", ""),
        (
            "tropical",
            include_str!("../../plugins/themes/tropical.lua"),
        ),
        ("galaxy", include_str!("../../plugins/themes/galaxy.lua")),
        (
            "transparent",
            include_str!("../../plugins/themes/transparent.lua"),
        ),
        (
            "default16",
            include_str!("../../plugins/themes/default16.lua"),
        ),
        ("omni", include_str!("../../plugins/themes/omni.lua")),
    ] {
        names.push(name);
        themes.set(name, source)?;
    }
    session.set("themes", themes)?;
    session.set("theme_names", names)?;
    let diagnose = lua.create_function(move |lua, source: String| {
        background(lua, move || Ok(crate::diagnose::setup_warnings(&source)))
    })?;
    let wrap_rows = lua.create_function(|_, (text, width): (String, i64)| {
        Ok(splits::text_rows(&text, true, width)
            .map(str::to_owned)
            .collect::<Vec<_>>())
    })?;
    session.set("diagnose", diagnose)?;
    session.set("wrap_rows", wrap_rows)?;
    lua.load(include_str!("../plugin/assistant.lua"))
        .set_name("Ox setup")
        .call::<()>((session.clone(), existing))?;
    Ok(session)
}

fn interact(lua: &Lua, owner: &AnyUserData, session: &Table) -> Result<()> {
    // Setup owns the keyboard until its last split closes. The sample document
    // is just a preview, so clicks and commands must never edit or save it.
    let mut last_tick = Instant::now();
    while !ged!(owner).splits.is_empty() {
        let tick = session.get::<Option<Function>>("tick")?;
        if last_tick.elapsed() >= Duration::from_millis(90) {
            if let Some(tick) = &tick {
                tick.call::<()>(())?;
            }
            last_tick = Instant::now();
        }
        ged!(mut owner).render(lua)?;
        let Some(event) = events::poll_terminal(&mut ged!(mut owner)) else {
            continue;
        };
        match event {
            Event::Resize(..) => {
                ged!(mut owner).split_frame(ui::size()?);
                session.call_function::<()>("resize", ())?;
            }
            Event::Mouse(m) if !ged!(owner).splits.contains(m.column, m.row) => (),
            _ => {
                splits::route(owner, &event);
            }
        }
    }
    Ok(())
}
