//! Text of another app: the hotkey reads what is selected there (UI Automation first, else `Ctrl` + `C`); a point
//! on the screen (`Ctrl` + `Alt` + click, or a resting pointer) reads on from there.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::UI::Accessibility::{
    SetWinEventHook, HWINEVENTHOOK, CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextRange, IUIAutomationTreeWalker, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_HyperlinkControlTypeId, UIA_MenuBarControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_RadioButtonControlTypeId,
    UIA_ScrollBarControlTypeId, UIA_SliderControlTypeId, UIA_SpinnerControlTypeId, UIA_SplitButtonControlTypeId, UIA_TabItemControlTypeId, UIA_TitleBarControlTypeId, UIA_ToolBarControlTypeId, UIA_CONTROLTYPE_ID, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Paragraph, TextUnit_Word, UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TextPatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT, PostMessageW, SetForegroundWindow, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
};

use crate::buttons;
use crate::editor::tidy;
use crate::inview::{self, More};
use crate::pagemark::{self, Source};
use crate::{hook, nvim, press, strip, wordweb, with_app};

mod keys;
pub use keys::late;
use keys::{copied, done, lost, put_back, CLIP_SEEN};

/// Posted to the window with a boxed `Got` in `lparam`.
pub const WM_OTHER: u32 = WM_APP + 2;
pub const HOTKEY: i32 = 1;
/// Switches point-to-read on and off.
pub const HOTKEY_HOVER: i32 = 2;
/// A look at a resting pointer is under way: no second one.
static LOOKING: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Copy, PartialEq)]
pub enum How {
    Keys,
    Click,
    /// A click with `Click to read` on, which the app got too: on a thing to press or type in, nothing is read.
    Plain,
    Hover,
    /// `Read selection`.
    Button,
    /// A selection made while the floating bar's `Read selection` is on.
    Select,
    /// The next screen of the text being read.
    Next,
}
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
    /// What is read after this, once the app has been scrolled to it.
    more: Option<More>,
    /// The text is nvim's: its cursor goes along.
    nvim: Option<nvim::Place>,
    /// For `Next`: the count of stops when it was asked for. Else: the number in `ASKED` then.
    turn: u32,
}

/// Stops of the reading so far: a next screen asked for before one is not read.
static STOPS: AtomicU32 = AtomicU32::new(0);
/// The number of the latest ask for text by the user: what an older one brings, or one from before a stop, is not read.
static ASKED: AtomicU32 = AtomicU32::new(0);

/// A new ask of the user, or a stop: whatever is still on its way is dropped. Gives the new number.
pub fn newer() -> u32 {
    ASKED.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}
/// A next screen is being taken.
static FETCHING: AtomicBool = AtomicBool::new(false);

pub fn fetching() -> bool {
    FETCHING.load(Ordering::Relaxed)
}

pub fn forget_next() {
    STOPS.fetch_add(1, Ordering::Relaxed);
    FETCHING.store(false, Ordering::Relaxed);
}

/// The lines in view have been read: scrolls the app and takes the next ones.
pub fn next(hwnd: HWND, more: More) {
    let (window, turn) = (hwnd.0 as isize, STOPS.load(Ordering::Relaxed));
    FETCHING.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
            FETCHING.store(false, Ordering::Relaxed);
            return;
        }
        let app = more.window;
        // a panic must not leave `FETCHING` set: a right click anywhere would be taken for as long
        let found = catch_unwind(AssertUnwindSafe(move || next_words(more, turn))).ok().flatten();
        if let Some((text, range, more)) = found {
            let source = Some(Source { range, window: app });
            post(window, Got { text: Some(text), restore: None, how: How::Next, para: String::new(), source, bar: None, more, turn, nvim: None });
        } else if turn == STOPS.load(Ordering::Relaxed) {
            FETCHING.store(false, Ordering::Relaxed);
            // nothing more to read: the marks and the caption go
            post(window, Got { text: None, restore: None, how: How::Next, para: String::new(), source: None, bar: None, more: None, turn, nvim: None });
        }
        unsafe { CoUninitialize() };
    });
}

/// The next screen that has words: one with only buttons is scrolled past.
fn next_words(mut more: More, turn: u32) -> Option<(String, IUIAutomationTextRange, Option<More>)> {
    // a few at most: an app that does not move must not hold us
    for _ in (0..5).take_while(|_| turn == STOPS.load(Ordering::Relaxed)) {
        let pattern = more.pattern();
        let (range, after) = inview::scroll(&more, || turn == STOPS.load(Ordering::Relaxed))?;
        let text = words(&pattern, &range, true).ok()?;
        if !text.trim().is_empty() {
            return Some((text, range, after));
        }
        more = after?;
    }
    None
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
    let turn = newer();
    std::thread::spawn(move || {
        // the app takes a moment to have its focus back
        std::thread::sleep(Duration::from_millis(250));
        let mut got = match selection(&[]) {
            Some((text, range)) => Got { text: Some(text), restore: None, how: How::Button, para: String::new(), source: Some(Source { range, window: target }), bar: None, more: None, turn: 0, nvim: None },
            None => copied(window, HWND(target as *mut core::ffi::c_void)),
        };
        got.how = How::Button;
        got.turn = turn;
        post(window, got);
    });
    true
}

/// Fetches on its own thread: another app can be slow to answer.
pub fn fetch(hwnd: HWND) {
    let (window, target) = (hwnd.0 as isize, unsafe { GetForegroundWindow() }.0 as isize);
    let turn = newer();
    std::thread::spawn(move || {
        let mut got = match selection(&[]) {
            Some((text, range)) => Got { text: Some(text), restore: None, how: How::Keys, para: String::new(), source: Some(Source { range, window: target }), bar: None, more: None, turn: 0, nvim: None },
            None => copied(window, HWND(target as *mut core::ffi::c_void)),
        };
        got.turn = turn;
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
    let asked = ASKED.load(Ordering::Relaxed);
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
        // a newer selection may have been made during the look
        if PICKS.load(Ordering::Relaxed) != turn {
            return;
        }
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
        let source = Some(Source { range, window: app });
        post(window, Got { text: Some(text), restore: None, how: How::Select, para: String::new(), source, bar: Some(start), more: None, turn: asked, nvim: None });
    });
}

/// The text from the screen point (`x`, `y`) to the end of its document.
pub fn fetch_at(hwnd: HWND, x: i32, y: i32, how: How) {
    if how == How::Hover && LOOKING.swap(true, Ordering::Relaxed) {
        return;
    }
    let window = hwnd.0 as isize;
    let turn = if matches!(how, How::Click | How::Plain) { newer() } else { ASKED.load(Ordering::Relaxed) };
    std::thread::spawn(move || {
        let clicked = matches!(how, How::Click | How::Plain);
        if let Some((text, place)) = clicked.then(|| wordweb::own(POINT { x, y })).flatten() {
            let bar = (how == How::Plain).then_some((x, y));
            return post(window, Got { text: Some(text), restore: None, how, para: String::new(), source: None, bar, more: None, turn, nvim: place });
        }
        // a panic must not leave `LOOKING` set: nothing would be pointed at again
        let found = catch_unwind(|| at_point(POINT { x, y }, how)).ok().flatten();
        if how == How::Hover {
            LOOKING.store(false, Ordering::Relaxed);
        }
        let app = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) }.0 as isize;
        let (text, para, source) = found.map_or((None, String::new(), None), |(t, p, range, more)| (Some((t, more)), p, Some(Source { range, window: app })));
        let (text, more) = text.map_or((None, None), |(t, more)| (Some(t), more.map(|mut m: More| {
            m.window = app;
            m
        })));
        let bar = (how == How::Plain && text.is_some()).then_some((x, y));
        post(window, Got { text, restore: None, how, para, source, bar, more, turn, nvim: None });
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

/// Whether a click there presses or types: the element or one it is in, up to the page, is a control.
pub fn acts(walker: &IUIAutomationTreeWalker, mut element: IUIAutomationElement) -> bool {
    const CONTROLS: [UIA_CONTROLTYPE_ID; 16] = [
        UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_MenuBarControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId,
        UIA_RadioButtonControlTypeId, UIA_ScrollBarControlTypeId, UIA_SliderControlTypeId, UIA_SpinnerControlTypeId, UIA_SplitButtonControlTypeId, UIA_TabItemControlTypeId, UIA_TitleBarControlTypeId, UIA_ToolBarControlTypeId,
    ];
    for _ in 0..64 {
        let Ok(kind) = (unsafe { element.CurrentControlType() }) else { break };
        if CONTROLS.contains(&kind) {
            return true;
        }
        if kind == UIA_DocumentControlTypeId {
            break;
        }
        let Ok(parent) = (unsafe { walker.GetParentElement(&element) }) else { break };
        element = parent;
    }
    false
}

/// (text from the point on, its paragraph). The text pattern is often on a parent of what is under the point.
fn at_point(at: POINT, how: How) -> Option<(String, String, IUIAutomationTextRange, Option<More>)> {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return None;
    }
    let found = (|| -> Option<(String, String, IUIAutomationTextRange, Option<More>)> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let walker = uia.ControlViewWalker().ok()?;
            let mut element = uia.ElementFromPoint(at).ok()?;
            if how == How::Plain && (press::acted(at) || acts(&walker, element.clone())) {
                return None;
            }
            // a browser gives the text pattern to each run of text too (one line): climb to the page or box that
            // holds it. With neither, the outermost one found is taken.
            let mut pattern = None;
            for _ in 0..64 {
                if let Ok(p) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
                    pattern = Some(p);
                    if element.CurrentControlType().is_ok_and(|t| t == UIA_DocumentControlTypeId || t == UIA_EditControlTypeId) {
                        break;
                    }
                }
                let Ok(parent) = walker.GetParentElement(&element) else { break };
                element = parent;
            }
            let pattern = pattern?;
            let range = pattern.RangeFromPoint(at).ok()?;
            range.ExpandToEnclosingUnit(TextUnit_Paragraph).ok()?;
            if how == How::Hover && !covers(&range, at) {
                return None;
            }
            let para = clean(range.GetText(MOST as i32).ok()?);
            // a click starts at the word, a resting pointer at the paragraph
            if matches!(how, How::Click | How::Plain) {
                let word = pattern.RangeFromPoint(at).ok()?;
                word.ExpandToEnclosingUnit(TextUnit_Word).ok()?;
                let (text, range, more) = rest(&pattern, word)?;
                return Some((text, para, range, more));
            }
            let (text, range, more) = rest(&pattern, range)?;
            Some((text, para, range, more))
        }
    })();
    unsafe { CoUninitialize() };
    found.filter(|(text, ..)| !text.trim().is_empty())
}

fn words(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange, in_view: bool) -> windows::core::Result<String> {
    // pictures and controls inside the text come as "object" marks
    Ok(tidy(&buttons::without(pattern, range, MOST as i32, in_view)?.replace('\u{fffc}', " ")))
}

/// The lines in view from `from` on, their text, and what waits below. An app that tells no lines in view is read to
/// the end of its document.
fn rest(pattern: &IUIAutomationTextPattern, from: IUIAutomationTextRange) -> Option<(String, IUIAutomationTextRange, Option<More>)> {
    unsafe {
        let all = pattern.DocumentRange().ok()?;
        from.MoveEndpointByRange(TextPatternRangeEndpoint_End, &all, TextPatternRangeEndpoint_End).ok()?;
    }
    let (part, more, in_view) = match inview::take(pattern, &from) {
        Some((part, more)) => (part, more, true),
        None => (from, None, false),
    };
    let text = words(pattern, &part, in_view).ok()?;
    Some((text, part, more))
}

/// `WM_OTHER`: the text has come. Puts the clipboard back, reads, marks the page. Gives where the floating bar goes.
pub fn arrived(hwnd: HWND, lp: LPARAM) -> Option<(i32, i32)> {
    // SAFETY: posted by `post` with a box that is now ours
    let mut got = unsafe { Box::from_raw(lp.0 as *mut Got) };
    // `Read selection` or `Click to read` switched off while we looked
    if got.how == How::Select && !hook::selecting() || got.how == How::Plain && !hook::armed() {
        return None;
    }
    let source = got.source.take();
    let more = got.more.take();
    let mut place = got.nvim.take();
    let kept = got.restore.as_ref().is_none_or(|old| put_back(hwnd, old));
    if got.restore.is_some() {
        done();
    }
    // stopped, or asked again, while we looked or the app scrolled
    let latest = if got.how == How::Next { &STOPS } else { &ASKED };
    if got.turn != latest.load(Ordering::Relaxed) {
        if !kept {
            lost();
        }
        return None;
    }
    with_app(|a| {
        match (&got.text, got.how) {
            // the reading was taken back while the next screen was on its way: it is asked for again at the end
            (_, How::Next) if !a.voice.ended() => forget_next(),
            // switched off while we looked, or the pointer still on the paragraph being read
            (_, How::Hover) if !a.hover || (a.voice.busy() && got.para == a.last_para) => {}
            (Some(text), _) => {
                a.last_para.clone_from(&got.para);
                a.read_other(hwnd, text);
                a.more = more;
                a.nvim = place.take();
                // copied text has no place: the last app's page must not be marked with it
                let Some(source) = source else { return pagemark::forget() };
                pagemark::take(source, a.text.ed.text().to_owned(), got.how == How::Next);
                a.mark_page();
            }
            // the hotkey with nothing selected stops
            (None, How::Keys) => a.stop_reading(),
            (None, How::Click) => a.panel.failed = Some("No readable text there.".to_owned()),
            (None, How::Hover | How::Select | How::Plain) => {}
            (None, How::Next) => a.end_next(),
            (None, How::Button) => a.panel.failed = Some("Nothing is selected there. In a terminal or nvim, copy the text first.".to_owned()),
        }
    });
    if !kept {
        lost();
    }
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
