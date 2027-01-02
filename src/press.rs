//! A plain click with `Click to read` on is looked at when the button goes down, before the app acts on it: a menu or
//! a dialog that closes at the click would leave other words under the pointer.

use std::sync::Mutex;
use std::thread::JoinHandle;

use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};

use crate::other::acts;

/// The look at the last press: its point, and whether a thing to press or type in was there.
static LOOK: Mutex<Option<(i32, i32, JoinHandle<bool>)>> = Mutex::new(None);

/// A press at `at`. Called from the mouse hook: the look has its own thread.
pub fn look(at: POINT) {
    let look = std::thread::spawn(move || {
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
            return false;
        }
        let found = (|| -> windows::core::Result<bool> {
            unsafe {
                let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                let walker = uia.ControlViewWalker()?;
                Ok(acts(&walker, uia.ElementFromPoint(at)?))
            }
        })();
        unsafe { CoUninitialize() };
        found.unwrap_or(false)
    });
    if let Ok(mut last) = LOOK.lock() {
        *last = Some((at.x, at.y, look));
    }
}

/// Whether the press at `at` was on a thing to press or type in. Waits for the look, so not for the window's thread.
pub fn acted(at: POINT) -> bool {
    // the lock is let go before the wait: the mouse hook takes it too
    let found = LOOK.lock().ok().and_then(|mut last| last.take_if(|l| (l.0, l.1) == (at.x, at.y)));
    found.is_some_and(|(.., look)| look.join().unwrap_or(false))
}
