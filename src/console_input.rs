#![cfg(windows)]

use crossterm::event::{Event, KeyCode, KeyModifiers};
use crossterm_winapi::{ConsoleMode, Handle};
use fresh_input_parser::InputParser;
use std::sync::{Mutex, PoisonError};
use std::{
    cell::RefCell, collections::VecDeque, fs::File, io, os::windows::io::AsRawHandle,
    time::Duration,
};
use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_TIMEOUT};
use windows_sys::Win32::System::Console::{
    CTRL_C_EVENT, ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS, ENABLE_LINE_INPUT, ENABLE_MOUSE_INPUT,
    ENABLE_PROCESSED_INPUT, ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT,
    ENABLE_WINDOW_INPUT, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::{
    Console::{INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, WINDOW_BUFFER_SIZE_EVENT},
    Threading::WaitForSingleObject,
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

/// Native key mode loses the bracketed paste delimiters in ConPTY.
fn editor_mode(original: u32, mouse: bool) -> u32 {
    let mut mode = original
        & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT | ENABLE_MOUSE_INPUT);
    mode |= ENABLE_WINDOW_INPUT | ENABLE_VIRTUAL_TERMINAL_INPUT;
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

#[derive(Default)]
struct Input {
    console: Option<File>,
    parser: InputParser,
    pending: VecDeque<Event>,
    units: Vec<u16>,
}

thread_local! {
    static INPUT: RefCell<Input> = RefCell::new(Input::default());
}

pub fn poll(timeout: Duration) -> io::Result<bool> {
    INPUT.with_borrow_mut(|input| input.poll(timeout))
}

pub fn read() -> io::Result<Event> {
    INPUT.with_borrow_mut(|input| {
        input
            .pending
            .pop_front()
            .ok_or(io::ErrorKind::WouldBlock.into())
    })
}

impl Input {
    fn poll(&mut self, timeout: Duration) -> io::Result<bool> {
        if !self.pending.is_empty() {
            return Ok(true);
        }
        // stdin may be a pipe. Read the same console buffer we put in VT mode.
        if self.console.is_none() {
            self.console = Some(File::open("CONIN$")?);
        }
        let handle = self.console.as_ref().unwrap().as_raw_handle();
        // The file owns the handle throughout the wait and read.
        match unsafe { WaitForSingleObject(handle, timeout.as_millis() as u32) } {
            WAIT_FAILED => return Err(io::Error::last_os_error()),
            WAIT_TIMEOUT => {
                if self.parser.escape_pending() {
                    let events = self.parser.flush();
                    self.enqueue(events);
                }
                return Ok(!self.pending.is_empty());
            }
            _ => {}
        }
        let mut records = [INPUT_RECORD::default(); 256];
        let mut count = 0;
        // ReadConsoleInputW initializes at most records.len() entries.
        if unsafe {
            ReadConsoleInputW(
                handle,
                records.as_mut_ptr(),
                records.len() as u32,
                &mut count,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        for record in &records[..count as usize] {
            match u32::from(record.EventType) {
                KEY_EVENT => {
                    // EventType identifies the active union member.
                    let key = unsafe { record.Event.KeyEvent };
                    let unit = unsafe { key.uChar.UnicodeChar };
                    // Modifier presses can interrupt even the paste delimiter.
                    // Alt+numpad Unicode arrives on Alt release instead.
                    const VK_MENU: u16 = 0x12;
                    // ConPTY sends Ctrl+Space as NUL (VT, space, or '@').
                    // Keep it in the stream so bracketed paste still takes precedence.
                    let has_text = unit != 0 || matches!(key.wVirtualKeyCode, 0 | 32 | 64);
                    if has_text && (key.bKeyDown != 0 || key.wVirtualKeyCode == VK_MENU) {
                        self.units
                            .extend(std::iter::repeat_n(unit, key.wRepeatCount.into()));
                    }
                }
                WINDOW_BUFFER_SIZE_EVENT => {
                    let (w, h) = crossterm::terminal::size()?;
                    self.pending.push_back(Event::Resize(w, h));
                }
                _ => {}
            }
        }
        // A UTF-16 surrogate pair may span two reads.
        let end =
            self.units.len() - usize::from(matches!(self.units.last(), Some(0xd800..=0xdbff)));
        let text = String::from_utf16_lossy(&self.units[..end]);
        self.units.drain(..end);
        let events = self.parser.parse(text.as_bytes());
        self.enqueue(events);
        Ok(!self.pending.is_empty())
    }

    fn enqueue(&mut self, events: Vec<fresh_input_parser::Event>) {
        for mut event in events.into_iter().filter_map(|event| event.into_crossterm()) {
            // The parser calls the legacy NUL chord Ctrl+@. Ox binds Ctrl+Space.
            if let Event::Key(key) = &mut event
                && key.code == KeyCode::Char('@') && key.modifiers == KeyModifiers::CONTROL
            {
                key.code = KeyCode::Char(' ');
            }
            if let Event::Paste(text) = &mut event {
                // Some terminals send just CR for pasted line breaks.
                if text.contains('\r') && !text.contains('\n') {
                    *text = text.replace('\r', "\n");
                }
            }
            self.pending.push_back(event);
        }
    }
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
