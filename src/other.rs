//! Text of another app: the hotkey reads what is selected there (UI Automation first, else `Ctrl` + `C`); a point
//! on the screen (`Ctrl` + `Alt` + click, or a resting pointer) reads on from there.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{CountClipboardFormats, GetClipboardSequenceNumber, IsClipboardFormatAvailable};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    SetWinEventHook, HWINEVENTHOOK, CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Paragraph, TextUnit_Word, TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TextPatternId, UIA_CONTROLTYPE_ID,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT, PostMessageW, SetForegroundWindow, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
};

use crate::editor::tidy;
use crate::pagemark::{self, Source};
use crate::{clipboard, hook, strip, times, with_app};

/// Words of the other app that are not read, each with its place in the text that is.
type LeftOut = Vec<(usize, String)>;
/// The most controls of one kind looked at.
const CONTROLS: i32 = 3000;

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
    /// A selection made while the floating bar's `Read selection` is on.
    Select,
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
    /// Where the floating bar goes: just above the beginning of the selection.
    bar: Option<(i32, i32)>,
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
        let mut got = match selection(&[]) {
            Some((text, range)) => Got { text: Some(text), restore: None, how: How::Button, para: String::new(), source: Some(Source { range, window: target, left_out: Vec::new() }), bar: None },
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
        let got = match selection(&[]) {
            Some((text, range)) => Got { text: Some(text), restore: None, how: How::Keys, para: String::new(), source: Some(Source { range, window: target, left_out: Vec::new() }), bar: None },
            None => copied(HWND(target as *mut core::ffi::c_void)),
        };
        post(window, got);
    });
}

/// The selections looked for so far: only the latest is read.
static PICKS: AtomicU32 = AtomicU32::new(0);

/// What a drag from `from` to `to` (or a double click) selected in the app in front: read, and its highlight taken
/// away. A drag that selected nothing (a scroll bar, a window) leaves an older selection elsewhere alone. UI
/// Automation only: no `Ctrl` + `C` on every drag.
pub fn fetch_selected(hwnd: HWND, from: POINT, to: POINT) {
    let window = hwnd.0 as isize;
    let turn = PICKS.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    std::thread::spawn(move || {
        // the app takes a moment to have the selection; a third click may follow
        std::thread::sleep(Duration::from_millis(250));
        if PICKS.load(Ordering::Relaxed) != turn {
            return;
        }
        let app = unsafe { GetForegroundWindow() }.0 as isize;
        // a busy app can be late with its selection: asked once more
        let found = selection(&[to, from]).or_else(|| {
            std::thread::sleep(Duration::from_millis(400));
            selection(&[to, from])
        });
        let Some((text, range)) = found else { return };
        let lines = pagemark::rects(&range);
        let by = |p: POINT| {
            let (x, y) = (f64::from(p.x), f64::from(p.y));
            lines.iter().any(|r| x >= r.0 - 40.0 && x <= r.0 + r.2 + 40.0 && y >= r.1 - 40.0 && y <= r.1 + r.3 + 40.0)
        };
        // an app that tells no places: taken as it is
        if !lines.is_empty() && !by(from) && !by(to) {
            return;
        }
        // the bar goes over the beginning: the left end of the highest line
        let first = lines.iter().min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
        let start = first.map_or((to.x, to.y), |r| (r.0 as i32, r.1 as i32));
        // an empty selection at its start: Chrome cannot remove one. A failed call leaves the highlight.
        unsafe {
            if let Ok(caret) = range.Clone() {
                if caret.MoveEndpointByRange(TextPatternRangeEndpoint_End, &range, TextPatternRangeEndpoint_Start).is_ok() {
                    let _ = caret.Select();
                }
            }
        }
        let source = Some(Source { range, window: app, left_out: Vec::new() });
        post(window, Got { text: Some(text), restore: None, how: How::Select, para: String::new(), source, bar: Some(start) });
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
        let (text, para, source) = found.map_or((None, String::new(), None), |(t, p, range, left_out)| (Some(t), p, Some(Source { range, window: app, left_out })));
        post(window, Got { text, restore: None, how, para, source, bar: None });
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
fn at_point(at: POINT, how: How) -> Option<(String, String, IUIAutomationTextRange, LeftOut)> {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let found = (|| -> Option<(String, String, IUIAutomationTextRange, LeftOut)> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let walker = uia.ControlViewWalker().ok()?;
            let mut element = uia.ElementFromPoint(at).ok()?;
            // a browser gives the text pattern to each run of text too (one line): climb to the page or box that
            // holds it. With neither, the outermost one found is taken.
            let mut pattern = None;
            for _ in 0..64 {
                if let Ok(p) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
                    pattern = Some((p, element.clone()));
                    if element.CurrentControlType().is_ok_and(|t| t == UIA_DocumentControlTypeId || t == UIA_EditControlTypeId) {
                        break;
                    }
                }
                let Ok(parent) = walker.GetParentElement(&element) else { break };
                element = parent;
            }
            let (pattern, holder) = pattern?;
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
                let (text, range, left_out) = rest(&uia, &holder, &pattern, word)?;
                return Some((text, para, range, left_out));
            }
            let (text, range, left_out) = rest(&uia, &holder, &pattern, range)?;
            Some((text, para, range, left_out))
        }
    })();
    unsafe { CoUninitialize() };
    found.filter(|(text, ..)| !text.trim().is_empty())
}

/// The controls of one kind inside `holder` that have a place in its text, in page order.
fn places(uia: &IUIAutomation, holder: &IUIAutomationElement, pattern: &IUIAutomationTextPattern, kind: UIA_CONTROLTYPE_ID) -> windows::core::Result<Vec<(IUIAutomationElement, IUIAutomationTextRange)>> {
    unsafe {
        let wanted = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))?;
        let found = holder.FindAll(TreeScope_Descendants, &wanted)?;
        let mut out = Vec::new();
        for i in 0..found.Length()?.min(CONTROLS) {
            let Ok(element) = found.GetElement(i) else { continue };
            if let Ok(range) = pattern.RangeFromChild(&element) {
                out.push((element, range));
            }
        }
        Ok(out)
    }
}

/// Ends `from` before the first box to type in after its start: what follows is the app's own (a chat's message box,
/// its buttons and notes), not the text.
fn stop_at_box(uia: &IUIAutomation, holder: &IUIAutomationElement, pattern: &IUIAutomationTextPattern, from: &IUIAutomationTextRange) -> windows::core::Result<()> {
    for (_, edit) in places(uia, holder, pattern, UIA_EditControlTypeId)? {
        unsafe {
            let after = from.CompareEndpoints(TextPatternRangeEndpoint_Start, &edit, TextPatternRangeEndpoint_Start)? < 0;
            if after && from.CompareEndpoints(TextPatternRangeEndpoint_End, &edit, TextPatternRangeEndpoint_Start)? > 0 {
                from.MoveEndpointByRange(TextPatternRangeEndpoint_End, &edit, TextPatternRangeEndpoint_Start)?;
            }
        }
    }
    Ok(())
}

fn words(range: &IUIAutomationTextRange) -> windows::core::Result<String> {
    Ok(tidy(&clean(unsafe { range.GetText(MOST as i32) }?)))
}

/// Where the words of a button are, from its start on: Chrome's own range of it can end after the first letter, so
/// its name is looked for there.
fn whole_button(element: &IUIAutomationElement, button: IUIAutomationTextRange, from: &IUIAutomationTextRange) -> windows::core::Result<IUIAutomationTextRange> {
    unsafe {
        let Ok(name) = element.CurrentName() else { return Ok(button) };
        if name.is_empty() {
            return Ok(button);
        }
        let ahead = from.Clone()?;
        ahead.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &button, TextPatternRangeEndpoint_Start)?;
        // not found: the app's range stays
        let Ok(found) = ahead.FindText(&name, false, true) else { return Ok(button) };
        let here = found.CompareEndpoints(TextPatternRangeEndpoint_Start, &ahead, TextPatternRangeEndpoint_Start)? == 0;
        let longer = found.CompareEndpoints(TextPatternRangeEndpoint_End, &button, TextPatternRangeEndpoint_End)? > 0;
        Ok(if here && longer { found } else { button })
    }
}

/// The text of `from` without the words of its buttons (`Copy`, `Retry`), and what was left out where.
fn without_buttons(uia: &IUIAutomation, holder: &IUIAutomationElement, pattern: &IUIAutomationTextPattern, from: &IUIAutomationTextRange) -> windows::core::Result<(String, LeftOut)> {
    let (mut text, mut left_out) = (String::new(), LeftOut::new());
    unsafe {
        // what is still to be taken
        let left = from.Clone()?;
        for (element, button) in places(uia, holder, pattern, UIA_ButtonControlTypeId)? {
            // before the start, inside the one before, or past the end
            if button.CompareEndpoints(TextPatternRangeEndpoint_Start, &left, TextPatternRangeEndpoint_Start)? < 0 || button.CompareEndpoints(TextPatternRangeEndpoint_End, from, TextPatternRangeEndpoint_End)? > 0 {
                continue;
            }
            let button = whole_button(&element, button, from)?;
            let skipped = words(&button)?;
            if skipped.is_empty() {
                continue;
            }
            let piece = left.Clone()?;
            piece.MoveEndpointByRange(TextPatternRangeEndpoint_End, &button, TextPatternRangeEndpoint_Start)?;
            text.push_str(&words(&piece)?);
            text.push('\n');
            left_out.push((text.len(), skipped));
            left.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &button, TextPatternRangeEndpoint_End)?;
        }
        text.push_str(&words(&left)?);
    }
    Ok(times::leave_out(&text, left_out))
}

/// `from` stretched to the end of its document or its message box, and its text.
fn rest(uia: &IUIAutomation, holder: &IUIAutomationElement, pattern: &IUIAutomationTextPattern, from: IUIAutomationTextRange) -> Option<(String, IUIAutomationTextRange, LeftOut)> {
    unsafe {
        let all = pattern.DocumentRange().ok()?;
        from.MoveEndpointByRange(TextPatternRangeEndpoint_End, &all, TextPatternRangeEndpoint_End).ok()?;
    }
    // an app that cannot be searched keeps the end, and its buttons
    let _ = stop_at_box(uia, holder, pattern, &from);
    let (text, left_out) = match without_buttons(uia, holder, pattern, &from) {
        Ok(found) => found,
        Err(_) => (words(&from).ok()?, LeftOut::new()),
    };
    Some((text, from, left_out))
}

/// `WM_OTHER`: the text has come. Puts the clipboard back, reads, marks the page. Gives where the floating bar goes.
pub fn arrived(hwnd: HWND, lp: LPARAM) -> Option<(i32, i32)> {
    // SAFETY: posted by `post` with a box that is now ours
    let mut got = unsafe { Box::from_raw(lp.0 as *mut Got) };
    // `Read selection` switched off while we looked
    if got.how == How::Select && !hook::selecting() {
        return None;
    }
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
            (None, How::Hover | How::Select) => {}
            (None, How::Button) => a.panel.failed = Some("Nothing is selected there. In a terminal or nvim, copy the text first.".to_owned()),
        }
    });
    strip::sync();
    got.bar
}

/// The selected text of the app in front, by UI Automation: asked at `points` (where a drag ended and began), then at
/// the focused element, each with its parents. A browser answers only on its page and text parts, and the focus can be
/// on a scrolling box or a button that has no text of its own.
fn selection(points: &[POINT]) -> Option<(String, IUIAutomationTextRange)> {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let found = (|| -> Option<(String, IUIAutomationTextRange)> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let walker = uia.ControlViewWalker().ok()?;
            let at = points.iter().map(|&p| uia.ElementFromPoint(p));
            for mut element in at.chain(std::iter::once_with(|| uia.GetFocusedElement())).flatten() {
                for _ in 0..64 {
                    if let Some(found) = selected(&element) {
                        return Some(found);
                    }
                    let Ok(parent) = walker.GetParentElement(&element) else { break };
                    element = parent;
                }
            }
            None
        }
    })();
    unsafe { CoUninitialize() };
    found
}

/// What is selected in the text of this one element; None when it has no text or nothing but space is selected.
fn selected(element: &IUIAutomationElement) -> Option<(String, IUIAutomationTextRange)> {
    unsafe {
        let pattern: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        let mut out = String::new();
        for i in 0..ranges.Length().ok()? {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&ranges.GetElement(i).ok()?.GetText(MOST as i32).ok()?.to_string());
        }
        let first = ranges.GetElement(0).ok()?;
        (!out.trim().is_empty()).then_some((out, first))
    }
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
    let none = Got { text: None, restore: None, how: How::Keys, para: String::new(), source: None, bar: None };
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
    Got { text, restore: old, how: How::Keys, para: String::new(), source: None, bar: None }
}
