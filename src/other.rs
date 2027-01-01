//! Text of another app: the hotkey reads what is selected there (UI Automation first, else `Ctrl` + `C`); a point
//! on the screen (`Ctrl` + `Alt` + click, or a resting pointer) reads on from there.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{CountClipboardFormats, GetClipboardSequenceNumber, IsClipboardFormatAvailable};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    SetWinEventHook, HWINEVENTHOOK, CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationElement5, IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Paragraph, TextUnit_Word, TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_MainLandmarkTypeId, UIA_TextPatternId, UIA_ToolBarControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT, PostMessageW, SetForegroundWindow, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
};

use crate::pagemark::{self, Source};
use crate::{clipboard, strip, with_app};

/// Posted to the window with a boxed `Got` in `lparam`.
pub const WM_OTHER: u32 = WM_APP + 2;
pub const HOTKEY: i32 = 1;
/// Switches point-to-read on and off.
pub const HOTKEY_HOVER: i32 = 2;
/// A look at a resting pointer is under way: no second one.
static LOOKING: AtomicBool = AtomicBool::new(false);
/// The clipboard number last seen: a terminal's text is read from it only when it has been copied since.
static CLIP_SEEN: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, PartialEq)]
pub enum How {
    Keys,
    Click,
    Hover,
    /// `Read selection`.
    Button,
}
const CF_UNICODETEXT: u32 = 13;
/// The most that is taken, in UTF-16 units.
const MOST: usize = 1_000_000;

pub struct Got {
    pub text: Option<String>,
    /// The clipboard as it was before our copy: to be put back by the window (the clipboard wants an owner on its thread).
    pub restore: Option<String>,
    how: How,
    /// The paragraph under the point, to tell a new place from the one being read.
    para: String,
    /// Where the text is in the other app, for the marks on its page; None = the app tells no places.
    source: Option<Source>,
}

/// `Ctrl` + `Alt` + `R` and `H`. False = another program has one of them.
pub fn register(hwnd: HWND) -> bool {
    let add = |id, vk: u8| unsafe { RegisterHotKey(Some(hwnd), id, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(vk)) }.is_ok();
    // both are tried
    let (read, hover) = (add(HOTKEY, b'R'), add(HOTKEY_HOVER, b'H'));
    read && hover
}

fn post(window: isize, got: Got) {
    let raw = Box::into_raw(Box::new(got));
    if unsafe { PostMessageW(Some(HWND(window as *mut core::ffi::c_void)), WM_OTHER, WPARAM(0), LPARAM(raw as isize)) }.is_err() {
        // SAFETY: not delivered, so still ours
        drop(unsafe { Box::from_raw(raw) });
    }
}

/// The window of another app that had the keys last: what `Read selection` reads.
static LAST: AtomicIsize = AtomicIsize::new(0);

fn class_of(window: HWND) -> String {
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(window, &mut class) }.max(0) as usize;
    String::from_utf16_lossy(&class[..n])
}

/// The taskbar, the desktop, the task switcher: never the app to read.
pub fn shell(window: HWND) -> bool {
    matches!(
        class_of(window).as_str(),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" | "XamlExplorerHostIslandWindow" | "Progman" | "WorkerW"
    )
}

fn remember(window: HWND) {
    let mut process = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    if !window.0.is_null() && process != std::process::id() && !shell(window) {
        LAST.store(window.0 as isize, Ordering::Relaxed);
    }
}

unsafe extern "system" fn foreground(_: HWINEVENTHOOK, _: u32, window: HWND, _: i32, _: i32, _: u32, _: u32) {
    remember(window);
}

/// Notes each app that comes to the front, through the message loop of this thread. Ends with the program.
pub fn watch_foreground() {
    // what was copied before the start is not read
    CLIP_SEEN.store(unsafe { GetClipboardSequenceNumber() }, Ordering::Relaxed);
    remember(unsafe { GetForegroundWindow() });
    // without it `Read selection` says to select first
    unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(foreground), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
}

/// `Read selection`: the app used last gets the keys back, then its selection is read. False = there is none.
pub fn fetch_last(hwnd: HWND) -> bool {
    let (window, target) = (hwnd.0 as isize, LAST.load(Ordering::Relaxed));
    if target == 0 || !unsafe { SetForegroundWindow(HWND(target as *mut core::ffi::c_void)) }.as_bool() {
        return false;
    }
    std::thread::spawn(move || {
        // the app takes a moment to have its focus back
        std::thread::sleep(Duration::from_millis(250));
        let mut got = match selection() {
            Some((text, range)) => Got { text: Some(text), restore: None, how: How::Button, para: String::new(), source: Some(Source { range, window: target }) },
            None => copied(HWND(target as *mut core::ffi::c_void)),
        };
        got.how = How::Button;
        post(window, got);
    });
    true
}

/// Fetches on its own thread: another app can be slow to answer.
pub fn fetch(hwnd: HWND) {
    let (window, target) = (hwnd.0 as isize, unsafe { GetForegroundWindow() }.0 as isize);
    std::thread::spawn(move || {
        let got = match selection() {
            Some((text, range)) => Got { text: Some(text), restore: None, how: How::Keys, para: String::new(), source: Some(Source { range, window: target }) },
            None => copied(HWND(target as *mut core::ffi::c_void)),
        };
        post(window, got);
    });
}

/// The text from the screen point (`x`, `y`) to the end of its document.
pub fn fetch_at(hwnd: HWND, x: i32, y: i32, how: How) {
    if how == How::Hover && LOOKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let window = hwnd.0 as isize;
    std::thread::spawn(move || {
        let found = at_point(POINT { x, y }, how);
        if how == How::Hover {
            LOOKING.store(false, Ordering::Relaxed);
        }
        let app = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) }.0 as isize;
        let (text, para, source) = found.map_or((None, String::new(), None), |(t, p, range)| (Some(t), p, Some(Source { range, window: app })));
        post(window, Got { text, restore: None, how, para, source });
    });
}

fn clean(text: windows::core::BSTR) -> String {
    // pictures and controls inside the text come as "object" marks
    text.to_string().replace('\u{fffc}', " ")
}

/// A resting pointer must be on the text itself: a point beside it gives the nearest text.
fn covers(range: &IUIAutomationTextRange, at: POINT) -> bool {
    let (x, y) = (f64::from(at.x), f64::from(at.y));
    pagemark::rects(range).iter().any(|r| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3)
}

/// (text from the point on, its paragraph). The text pattern is often on a parent of what is under the point.
fn at_point(at: POINT, how: How) -> Option<(String, String, IUIAutomationTextRange)> {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let found = (|| -> Option<(String, String, IUIAutomationTextRange)> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let walker = uia.ControlViewWalker().ok()?;
            let mut element = uia.ElementFromPoint(at).ok()?;
            // a page's main part: reading ends with it, not in the side bar or footer
            let main = main_part(&uia, &element);
            let mut pattern = None;
            for _ in 0..12 {
                if let Ok(p) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
                    pattern = Some(p);
                    break;
                }
                element = walker.GetParentElement(&element).ok()?;
            }
            let pattern = pattern?;
            let range = pattern.RangeFromPoint(at).ok()?;
            range.ExpandToEnclosingUnit(TextUnit_Paragraph).ok()?;
            if how == How::Hover && !covers(&range, at) {
                return None;
            }
            let para = clean(range.GetText(MOST as i32).ok()?);
            // a click starts at the word, a resting pointer at the paragraph
            if how == How::Click {
                let word = pattern.RangeFromPoint(at).ok()?;
                word.ExpandToEnclosingUnit(TextUnit_Word).ok()?;
                let (text, range) = rest(&uia, &element, &pattern, word, main.as_ref())?;
                return Some((text, para, range));
            }
            let (text, range) = rest(&uia, &element, &pattern, range, main.as_ref())?;
            Some((text, para, range))
        }
    })();
    unsafe { CoUninitialize() };
    found.filter(|(text, ..)| !text.trim().is_empty())
}

/// The `main` landmark that holds `element`, if the app tells one.
fn main_part(uia: &IUIAutomation, element: &IUIAutomationElement) -> Option<IUIAutomationElement> {
    unsafe {
        let walker = uia.ControlViewWalker().ok()?;
        let mut element = element.clone();
        for _ in 0..40 {
            if element.cast::<IUIAutomationElement5>().and_then(|e| e.CurrentLandmarkType()).is_ok_and(|t| t == UIA_MainLandmarkTypeId) {
                return Some(element);
            }
            element = walker.GetParentElement(&element).ok()?;
        }
        None
    }
}

/// Ends `from` before the first box to type in, or tool bar, that comes after its start: what follows is the app's
/// own (a chat's message box, its buttons and notes), not the text.
fn stop_at_controls(uia: &IUIAutomation, document: &IUIAutomationElement, pattern: &IUIAutomationTextPattern, from: &IUIAutomationTextRange) -> windows::core::Result<()> {
    for kind in [UIA_EditControlTypeId, UIA_ToolBarControlTypeId] {
        unsafe {
            let wanted = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))?;
            let found = document.FindAll(TreeScope_Descendants, &wanted)?;
            for i in 0..found.Length()?.min(100) {
                // one without a place in the text cuts nothing
                let Ok(control) = found.GetElement(i).and_then(|e| pattern.RangeFromChild(&e)) else { continue };
                let after = from.CompareEndpoints(TextPatternRangeEndpoint_Start, &control, TextPatternRangeEndpoint_Start)? < 0;
                if after && from.CompareEndpoints(TextPatternRangeEndpoint_End, &control, TextPatternRangeEndpoint_Start)? > 0 {
                    from.MoveEndpointByRange(TextPatternRangeEndpoint_End, &control, TextPatternRangeEndpoint_Start)?;
                }
            }
        }
    }
    Ok(())
}

fn rest(uia: &IUIAutomation, document: &IUIAutomationElement, pattern: &IUIAutomationTextPattern, from: IUIAutomationTextRange, main: Option<&IUIAutomationElement>) -> Option<(String, IUIAutomationTextRange)> {
    unsafe {
        let all = pattern.DocumentRange().ok()?;
        from.MoveEndpointByRange(TextPatternRangeEndpoint_End, &all, TextPatternRangeEndpoint_End).ok()?;
        // no range for it (the text pattern is inside it): the end stays
        if let Some(main) = main.and_then(|m| pattern.RangeFromChild(m).ok()) {
            from.MoveEndpointByRange(TextPatternRangeEndpoint_End, &main, TextPatternRangeEndpoint_End).ok()?;
        }
        // an app that cannot be searched keeps the end
        let _ = stop_at_controls(uia, document, pattern, &from);
        let text = clean(from.GetText(MOST as i32).ok()?);
        Some((text, from))
    }
}

/// `WM_OTHER`: the text has come. Puts the clipboard back, reads, marks the page.
pub fn arrived(hwnd: HWND, lp: LPARAM) {
    // SAFETY: posted by `post` with a box that is now ours
    let mut got = unsafe { Box::from_raw(lp.0 as *mut Got) };
    let source = got.source.take();
    if let Some(old) = &got.restore {
        // a failed call leaves the copied text on the clipboard
        let _ = clipboard::copy(hwnd, &old.replace('\r', ""));
        // our own writing is not a new copy
        CLIP_SEEN.store(unsafe { GetClipboardSequenceNumber() }, Ordering::Relaxed);
    }
    with_app(|a| {
        match (&got.text, got.how) {
            // switched off while we looked, or the pointer still on the paragraph being read
            (_, How::Hover) if !a.hover || (a.voice.busy() && got.para == a.last_para) => {}
            (Some(text), _) => {
                a.last_para.clone_from(&got.para);
                a.read_other(hwnd, text);
                if let Some(source) = source {
                    pagemark::take(source, a.text.ed.text().to_owned());
                    a.mark_page();
                }
            }
            // the hotkey with nothing selected stops
            (None, How::Keys) => a.stop_reading(),
            (None, How::Click) => a.panel.failed = Some("No readable text there.".to_owned()),
            (None, How::Hover) => {}
            (None, How::Button) => a.panel.failed = Some("Nothing is selected there. In a terminal or nvim, copy the text first.".to_owned()),
        }
    });
    strip::sync();
}

/// The selected text of the focused element, by UI Automation.
fn selection() -> Option<(String, IUIAutomationTextRange)> {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let text = (|| -> windows::core::Result<(String, IUIAutomationTextRange)> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let pattern: IUIAutomationTextPattern = uia.GetFocusedElement()?.GetCurrentPatternAs(UIA_TextPatternId)?;
            let ranges = pattern.GetSelection()?;
            let mut out = String::new();
            for i in 0..ranges.Length()? {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&ranges.GetElement(i)?.GetText(MOST as i32)?.to_string());
            }
            // the first selected range is where the marks start looking
            Ok((out, ranges.GetElement(0)?))
        }
    })();
    unsafe { CoUninitialize() };
    text.ok().filter(|(t, _)| !t.trim().is_empty())
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Sends `Ctrl` + `C` and takes the text. Not when the clipboard holds something other than text (it could not be put
/// back). Never in a terminal (it would stop the running program): programs there (nvim) keep their selection to
/// themselves, so what was copied since the last look is read.
fn copied(target: HWND) -> Got {
    let none = Got { text: None, restore: None, how: How::Keys, para: String::new(), source: None };
    let class = class_of(target);
    if matches!(class.as_str(), "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" | "mintty" | "VirtualConsoleClass" | "org.wezfurlong.wezterm") {
        let now = unsafe { GetClipboardSequenceNumber() };
        if CLIP_SEEN.swap(now, Ordering::Relaxed) == now {
            return none;
        }
        let text = clipboard::paste(None, MOST).filter(|t| !t.trim().is_empty());
        return Got { text, ..none };
    }
    let has_text = unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_ok();
    if !has_text && unsafe { CountClipboardFormats() } != 0 {
        return none;
    }
    // the keys of the hotkey must be up, or the app sees Ctrl + Alt + C
    let since = Instant::now();
    while down(VK_CONTROL) || down(VK_MENU) || down(VK_SHIFT) || down(VK_LWIN) || down(VK_RWIN) {
        if since.elapsed() > Duration::from_secs(2) {
            return none;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let old = has_text.then(|| clipboard::paste(None, MOST)).flatten();
    let before = unsafe { GetClipboardSequenceNumber() };
    let c = VIRTUAL_KEY(u16::from(b'C'));
    let keys = [key(VK_CONTROL, false), key(c, false), key(c, true), key(VK_CONTROL, true)];
    if unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) } == 0 {
        return none;
    }
    while unsafe { GetClipboardSequenceNumber() } == before {
        if since.elapsed() > Duration::from_secs(3) {
            return none;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // the app may still be writing the clipboard
    std::thread::sleep(Duration::from_millis(50));
    let text = clipboard::paste(None, MOST).filter(|t| !t.trim().is_empty());
    Got { text, restore: old, how: How::Keys, para: String::new(), source: None }
}
