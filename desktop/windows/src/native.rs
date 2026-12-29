use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io,
    os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    path::Path,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

use anyhow::{Context as _, Result};
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use tokio::sync::mpsc::UnboundedSender;
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
    UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
};

use crate::shell::{Event, TITLE};

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

pub(super) fn alert(message: &str) {
    // SAFETY: Both strings are NUL-terminated and remain live until the modal returns.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            wide(message).as_ptr(),
            wide(TITLE).as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub(super) struct Instance {
    event: Arc<OwnedHandle>,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Instance {
    pub(super) fn claim(dir: &Path, sender: UnboundedSender<Event>) -> Result<Option<Self>> {
        std::fs::create_dir_all(dir)?;
        let mut hash = DefaultHasher::new();
        dir.canonicalize()?.to_string_lossy().to_lowercase().hash(&mut hash);
        let name = wide(&format!("Local\\ClashVergeGPUI-{:016x}", hash.finish()));
        // SAFETY: The event uses default security and a live UTF-16 name. GetLastError must immediately follow creation.
        let (raw, status) = unsafe {
            let raw = CreateEventW(ptr::null(), 0, 0, name.as_ptr());
            (raw, GetLastError())
        };
        if raw.is_null() {
            return Err(io::Error::from_raw_os_error(status as i32)).context("Cannot create the instance event");
        }
        // SAFETY: The non-null event handle is transferred exactly once.
        let event = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
        if status == ERROR_ALREADY_EXISTS {
            // SAFETY: The event handle remains owned until this function returns.
            if unsafe { SetEvent(raw) } == 0 {
                return Err(io::Error::last_os_error()).context("Cannot activate the running instance");
            }
            return Ok(None);
        }
        let closing = Arc::new(AtomicBool::new(false));
        let handle = Arc::clone(&event);
        let stop = Arc::clone(&closing);
        let thread = thread::Builder::new()
            .name("window-activation".to_owned())
            .spawn(move || {
                // SAFETY: The thread retains an independent Arc to the event throughout each wait.
                while unsafe { WaitForSingleObject(handle.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0 {
                    if stop.load(Ordering::Acquire) || sender.send(Event::Show).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Some(Self {
            event,
            closing,
            thread: Some(thread),
        }))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        // SAFETY: The event and waiting thread remain live until the join below.
        unsafe { SetEvent(self.event.as_raw_handle()) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) struct Shortcut {
    manager: GlobalHotKeyManager,
    key: HotKey,
}

impl Shortcut {
    pub(super) fn listen(sender: UnboundedSender<Event>) {
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = sender.send(Event::Show);
            }
        }));
    }

    pub(super) fn register() -> Result<Self> {
        let manager = GlobalHotKeyManager::new()?;
        let key = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyV);
        manager.register(key)?;
        Ok(Self { manager, key })
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        let _ = self.manager.unregister(self.key);
    }
}
