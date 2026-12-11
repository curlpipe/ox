#![cfg(windows)]

use crossterm_winapi::{ConsoleMode, Handle};
use std::io;
use std::sync::{Mutex, PoisonError};
use windows_sys::Win32::System::Console::{
    CTRL_C_EVENT, ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS, ENABLE_LINE_INPUT, ENABLE_MOUSE_INPUT,
    ENABLE_PROCESSED_INPUT, ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT,
    ENABLE_WINDOW_INPUT, SetConsoleCtrlHandler,
};

static ORIGINAL_MODE: Mutex<Option<u32>> = Mutex::new(None);

unsafe extern "system" fn handle_interrupt(event: u32) -> i32 {
    // Raw Ctrl+C keystrokes still go to Copy. An out-of-band Ctrl+C signal
    // must not terminate the editor and discard unsaved text.
    i32::from(event == CTRL_C_EVENT)
}

fn set_interrupt_handler(enabled: bool) -> io::Result<()> {
    // The callback has static lifetime, the Win32 ABI, and touches no shared state.
    if unsafe { SetConsoleCtrlHandler(Some(handle_interrupt), i32::from(enabled)) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Crossterm reads native input records on Windows. Set raw input and
/// mouse capture together, since its mouse command replaces the mode.
fn editor_mode(original: u32, mouse: bool) -> u32 {
    let mut mode = original
        & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT
            | ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_MOUSE_INPUT);
    mode |= ENABLE_WINDOW_INPUT;
    if mouse {
        // Quick Edit consumes mouse events before they reach Crossterm.
        mode = (mode & !ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS | ENABLE_MOUSE_INPUT;
    }
    mode
}

pub fn enable(mouse: bool) -> io::Result<()> {
    // Read and set the console buffer Crossterm polls, even if stdin is redirected.
    let input = ConsoleMode::from(Handle::current_in_handle()?);
    let mut saved = ORIGINAL_MODE.lock().unwrap_or_else(PoisonError::into_inner);
    let original = match *saved {
        Some(mode) => mode,
        None => input.mode()?,
    };
    if saved.is_none() {
        set_interrupt_handler(true)?;
    }
    if let Err(error) = input.set_mode(editor_mode(original, mouse)) {
        if saved.is_none() {
            let _ = set_interrupt_handler(false);
        }
        return Err(error);
    }
    *saved = Some(original);
    Ok(())
}

pub fn restore() -> io::Result<()> {
    let mut saved = ORIGINAL_MODE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(original) = *saved {
        ConsoleMode::from(Handle::current_in_handle()?).set_mode(original)?;
        set_interrupt_handler(false)?;
        *saved = None;
    }
    Ok(())
}
