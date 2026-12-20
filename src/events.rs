use crate::{ged, handle_lua_error, CEvent, Editor, Feedback, KeyEvent, KeyEventKind, Result};
use crate::editor::{allowed_by_multi_cursor, handle_multiple_cursors, DocumentMouse};
use crate::{handle_event, run_editor_command};
use crossterm::event::{KeyCode, KeyModifiers};
#[cfg(not(windows))]
use crossterm::event::{poll, read};
#[cfg(windows)]
use crate::console_input::{poll, read};
use mlua::{AnyUserData, Lua};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorInput {
    Terminal(CEvent),
    DocumentMouse(DocumentMouse),
}

pub fn process_input(editor: &AnyUserData, lua: &Lua) -> Result<()> {
    crate::splits::notify_resize(editor);
    // Render if necessary
    {
        let mut editor = ged!(mut &editor);
        if !editor.macro_man.playing || editor.macro_man.just_completed {
            editor.render(lua)?;
        }
    }

    // Get an event
    let event = match wait_for_event(editor, lua)? {
        EditorInput::Terminal(event) => event,
        EditorInput::DocumentMouse(mouse) => {
            let mut editor = ged!(mut &editor);
            if let Some(doc) = editor.try_doc_mut() {
                mouse.apply(doc);
                editor.needs_rerender = true;
                editor.update_highlighter();
            }
            return Ok(());
        }
    };

    if !crate::splits::route(editor, &event) {
        process_document_event(editor, &event, lua)?;
    }
    // Both document and widget callbacks can queue editor commands.
    let command = ged!(editor).command.clone();
    if let Some(command) = command {
        run_editor_command(editor, &command, lua);
        ged!(mut editor).command = None;
    }
    ged!(mut editor).macro_man.event_start = None;
    Ok(())
}

fn process_document_event(editor: &AnyUserData, event: &CEvent, lua: &Lua) -> Result<()> {
    // Update macro state
    {
        let mut editor = ged!(mut &editor);
        let macros = &mut editor.macro_man;
        // A macro command can discard its invoking key and any prompt input.
        macros.event_start = Some(macros.sequence.len());
        macros.register(event.clone());
    }
    // Handle the event
    handle_event(editor, event, lua)?;

    // A selection belongs to one caret. Never mix replacement with extra insertions.
    if let Some(doc) = ged!(mut &editor).try_doc_mut()
        && !doc.is_selection_empty()
    {
        doc.clear_cursors();
    }
    // Deal with multiple cursors if present
    if allowed_by_multi_cursor(event)
        && ged!(&editor).active
        && ged!(&editor)
            .try_doc()
            .is_some_and(|doc| !doc.secondary_cursors.is_empty())
    {
        handle_multiple_cursors(editor, event, lua)?;
    } else {
        ged!(mut &editor).cursor_columns.clear();
    }

    // Update syntax highlighter
    ged!(mut &editor).update_highlighter();

    Ok(())
}

#[allow(unused_variables)]
pub fn term_force(editor: &AnyUserData) -> bool {
    #[cfg(not(target_os = "windows"))]
    return ged!(mut &editor).files.terminal_rerender();
    #[cfg(target_os = "windows")]
    return false;
}

pub fn mm_active(editor: &AnyUserData) -> bool {
    ged!(mut &editor).macro_man.playing
}

/// (should hold event, triggered by term force?)
pub fn hold_event(editor: &AnyUserData) -> (bool, bool) {
    let tf = term_force(editor);
    (
        matches!(
            (mm_active(editor), tf, poll(Duration::from_millis(50))),
            (false, false, Ok(false))
        ),
        !tf,
    )
}

#[allow(unused_variables)]
fn wait_for_event(editor: &AnyUserData, lua: &Lua) -> Result<EditorInput> {
    loop {
        // While waiting for an event to come along, service the task manager
        if !mm_active(editor) && ged!(editor).macro_man.pending.is_empty() {
            while let (true, was_term) = hold_event(editor) {
                let exec = ged!(mut &editor)
                    .config
                    .task_manager
                    .lock()
                    .unwrap()
                    .execution_list();
                for task in exec {
                    if let Ok(target) = lua.globals().get::<mlua::Function>(task.clone()) {
                        // Run the code
                        handle_lua_error("task", target.call(()), &mut ged!(mut &editor).feedback);
                    } else {
                        ged!(mut &editor).feedback =
                            Feedback::Warning(format!("Function '{task}' was not found"));
                    }
                }
                // If a terminal dictates, force a rerender
                #[cfg(not(target_os = "windows"))]
                if was_term {
                    ged!(mut &editor).needs_rerender = true;
                    ged!(mut &editor).render(lua)?;
                }
            }
        }

        // Attempt to get an event
        let Some(event) = get_event(&mut ged!(mut &editor)) else {
            // No event available, back to the beginning
            continue;
        };

        // Block certain events from passing through
        if !matches!(
            event,
            EditorInput::Terminal(CEvent::Key(KeyEvent {
                kind: KeyEventKind::Release,
                ..
            }))
        ) {
            return Ok(event);
        }
    }
}

/// Wait for event, but without the task manager (and it hogs editor)
pub fn wait_for_event_hog(editor: &mut Editor) -> CEvent {
    loop {
        match get_event(editor) {
            Some(EditorInput::Terminal(CEvent::Key(KeyEvent { kind: KeyEventKind::Release, .. }))) => (),
            Some(EditorInput::Terminal(event)) => return event,
            _ => (),
        }
    }
}

fn stop_playback(editor: &mut Editor) {
    editor.macro_man.playing = false;
    editor.macro_man.reps = 0;
    editor.needs_rerender = true;
    if let Some(doc) = editor.try_doc_mut() {
        doc.commit();
    }
}

// Find out where to source an event from and source it
fn get_event(editor: &mut Editor) -> Option<EditorInput> {
    if editor.macro_man.playing && editor.macro_man.reps == 0 {
        stop_playback(editor);
    }
    // Escape interrupts playback. Preserve other live input in arrival order.
    if editor.macro_man.playing && poll(Duration::ZERO).unwrap_or(false)
        && let Ok(event) = read()
    {
        if matches!(event, CEvent::Key(KeyEvent {
            code: KeyCode::Esc, kind: KeyEventKind::Press, ..
        })) {
            stop_playback(editor);
            return Some(EditorInput::Terminal(event));
        }
        editor.macro_man.pending.push_back(event);
    }
    if editor.macro_man.playing && editor.macro_man.ptr == 0 {
        editor.last_click = None;
    }
    if let Some(mut ev) = editor.macro_man.next() {
        // Resolve the replay payload before dispatching either paste hook.
        if let EditorInput::Terminal(CEvent::Paste(text)) = &mut ev {
            text.clone_from(&editor.terminal.last_copy);
        }
        Some(ev)
    } else if !editor.macro_man.pending.is_empty() || poll(Duration::from_millis(50)).ok()? {
        let mut event = editor.macro_man.pending.pop_front().or_else(|| read().ok())?;
        if cfg!(windows) {
            if let CEvent::Key(key) = &mut event {
                let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
                // Crossterm folds AltGr into Ctrl+Alt even for translated Unicode text.
                if key.modifiers.contains(alt_gr)
                    && matches!(key.code, KeyCode::Char(ch) if !ch.is_ascii() && !ch.is_control())
                {
                    key.modifiers.remove(alt_gr);
                }
            }
        }
        Some(EditorInput::Terminal(event))
    } else {
        None
    }
}
