//! `Speak controls`: says the control under a resting pointer, or the one the keyboard has come to, as `Save, button`.
//! One thread looks (UI Automation), one makes and plays the sound; the window between them drops what it hears while
//! a text is read aloud.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW, WM_APP};

use crate::chunks::{self, Maker, Sentence};
use crate::db::Db;
use crate::sound::{play, wav, Playing};
use crate::voice;
use crate::{maker, pron, with_app};

/// Posted to the window with the boxed words in `lparam`.
pub const WM_TELL: u32 = WM_APP + 10;
const LOOK: Duration = Duration::from_millis(200);
/// Looks with the pointer in one place before its control is said: 0.4 s.
const REST: u32 = 2;
/// The most of a name that is said, in letters: a list row can hold a whole message.
const MOST: usize = 200;

static ON: AtomicBool = AtomicBool::new(false);
/// Goes up when something else takes the sound: what is still being made is then dropped.
static TURN: AtomicU32 = AtomicU32::new(0);
static SAY: OnceLock<Sender<Order>> = OnceLock::new();

struct Order {
    words: String,
    folder: PathBuf,
    turn: u32,
}

pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
    if let Some(to) = SAY.get().filter(|_| !on) {
        // no words = let the model go
        let _ = to.send(Order { words: String::new(), folder: PathBuf::new(), turn: 0 });
    }
}

/// A reading is about to start: nothing here may speak over it.
pub fn hush() {
    TURN.fetch_add(1, Ordering::Relaxed);
}

/// Starts the two threads. Without them nothing is said; the rest works.
pub fn start(main: HWND) {
    let (to, from) = mpsc::channel();
    if SAY.set(to).is_ok() {
        std::thread::spawn(move || speak(&from));
        let main = main.0 as isize;
        std::thread::spawn(move || watch(main));
    }
}

/// `WM_TELL`: says the words, unless a text is being read.
pub fn arrived(lp: LPARAM) {
    // SAFETY: posted by `post` with a box that is now ours
    let words = unsafe { Box::from_raw(lp.0 as *mut String) };
    with_app(|a| {
        let reading = (a.voice.busy() && !a.voice.paused()) || a.preview.busy();
        if let Some(to) = SAY.get().filter(|_| a.settings.speak && !reading) {
            let _ = to.send(Order { words: *words, folder: a.settings.folder(), turn: TURN.load(Ordering::Relaxed) });
        }
    });
}

fn post(main: isize, words: String) {
    let raw = Box::into_raw(Box::new(words));
    if unsafe { PostMessageW(Some(HWND(main as *mut core::ffi::c_void)), WM_TELL, WPARAM(0), LPARAM(raw as isize)) }.is_err() {
        // SAFETY: not delivered, so still ours
        drop(unsafe { Box::from_raw(raw) });
    }
}

/// A control and what is said of it.
type Seen = (IUIAutomationElement, String);

/// True when `now` is the control of `last` and nothing new is to be said of it.
fn same(uia: &IUIAutomation, last: &Option<Seen>, now: &Seen) -> bool {
    last.as_ref().is_some_and(|(element, words)| *words == now.1 && unsafe { uia.CompareElements(element, &now.0) }.is_ok_and(|b| b.as_bool()))
}

fn watch(main: isize) {
    // SAFETY: this thread has no apartment yet; it keeps this one until the program ends
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let made: windows::core::Result<IUIAutomation> = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) };
    let Ok(uia) = made else { return };
    let Ok(walker) = (unsafe { uia.ControlViewWalker() }) else { return };
    let (mut at, mut rested) = (POINT::default(), 0u32);
    let (mut pointed, mut focused, mut said): (Option<Seen>, Option<Seen>, Option<Seen>) = (None, None, None);
    // the first look after switching on only notes where the keyboard is
    let mut fresh = true;
    loop {
        std::thread::sleep(LOOK);
        if !ON.load(Ordering::Relaxed) {
            (pointed, focused, said, fresh, rested) = (None, None, None, true, 0);
            continue;
        }
        let mut next = None;
        if let Some(now) = unsafe { uia.GetFocusedElement() }.ok().and_then(|e| control(&walker, e)) {
            if !same(&uia, &focused, &now) {
                if !fresh {
                    next = Some(now.clone());
                }
                focused = Some(now);
            }
        }
        fresh = false;
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) }.is_ok() {
            // a hand that trembles by a few pixels rests; a moved pointer is looked at again once it stops
            if (p.x - at.x).abs() <= 4 && (p.y - at.y).abs() <= 4 {
                rested = rested.saturating_add(1);
            } else {
                (at, rested) = (p, 0);
            }
            // not while dragging
            if rested == REST && unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } >= 0 {
                let now = unsafe { uia.ElementFromPoint(p) }.ok().and_then(|e| control(&walker, e));
                if let Some(now) = now.as_ref().filter(|n| !same(&uia, &pointed, n)) {
                    next = Some(now.clone());
                }
                // off every control: coming back says it again
                if now.is_none() {
                    said = None;
                }
                pointed = now;
            }
        }
        // pointer and keyboard on one control: once is enough
        if let Some(now) = next.filter(|n| !same(&uia, &said, n)) {
            post(main, now.1.clone());
            said = Some(now);
        }
    }
}

// the names are Windows' own
#[allow(non_upper_case_globals)]
fn kind(id: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
    Some(match id {
        UIA_ButtonControlTypeId | UIA_SplitButtonControlTypeId => "button",
        UIA_HyperlinkControlTypeId => "link",
        UIA_CheckBoxControlTypeId => "check box",
        UIA_RadioButtonControlTypeId => "radio button",
        UIA_MenuItemControlTypeId => "menu item",
        UIA_ListItemControlTypeId => "list item",
        UIA_TreeItemControlTypeId => "tree item",
        UIA_DataItemControlTypeId => "item",
        UIA_TabItemControlTypeId => "tab",
        UIA_EditControlTypeId => "text box",
        UIA_ComboBoxControlTypeId => "combo box",
        UIA_SliderControlTypeId => "slider",
        UIA_SpinnerControlTypeId => "number box",
        _ => return None,
    })
}

/// The control at `element` or just around it (the pointer is often on the picture or words inside a button), and what
/// is said of it. None for plain text, and for our own windows. What is typed in a box is never taken.
fn control(walker: &IUIAutomationTreeWalker, mut element: IUIAutomationElement) -> Option<Seen> {
    unsafe {
        if element.CurrentProcessId().ok()? as u32 == std::process::id() {
            return None;
        }
        for _ in 0..4 {
            if let Some(kind) = element.CurrentControlType().ok().and_then(kind) {
                let words = words(&element, kind);
                return Some((element, words));
            }
            element = walker.GetParentElement(&element).ok()?;
        }
    }
    None
}

/// `Save, button`, with the state after it.
fn words(element: &IUIAutomationElement, kind: &str) -> String {
    unsafe {
        let name: String = element.CurrentName().map(|n| n.to_string()).unwrap_or_default().chars().take(MOST).collect();
        // one line: the voice takes lines as paragraphs
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut out = if name.is_empty() { format!("Unnamed {kind}") } else { format!("{name}, {kind}") };
        if let Ok(toggle) = element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) {
            if let Ok(state) = toggle.CurrentToggleState() {
                out.push_str(if state == ToggleState_On {
                    ", checked"
                } else if state == ToggleState_Indeterminate {
                    ", partly checked"
                } else {
                    ", not checked"
                });
            }
        }
        if let Ok(item) = element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
            if item.CurrentIsSelected().is_ok_and(|b| b.as_bool()) {
                out.push_str(", selected");
            }
        }
        if let Ok(range) = element.GetCurrentPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId) {
            if let Ok(value) = range.CurrentValue() {
                out.push_str(&format!(", {}", (value * 100.0).round() / 100.0));
            }
        }
        if element.CurrentIsEnabled().is_ok_and(|b| !b.as_bool()) {
            out.push_str(", unavailable");
        }
        out
    }
}

/// Makes and plays the latest words. The model is loaded at the first and kept while `Speak controls` is on.
fn speak(orders: &Receiver<Order>) {
    // folder, voice, model
    let mut kept: Option<(PathBuf, usize, Maker)> = None;
    // the sound that plays: its memory stays until the next one
    let mut held: Option<Playing> = None;
    while let Ok(mut order) = orders.recv() {
        // only the latest counts
        while let Ok(later) = orders.try_recv() {
            order = later;
        }
        // a panic costs these words and the model, not every control after them
        if catch_unwind(AssertUnwindSafe(|| say(&order, &mut kept, &mut held))).is_err() {
            kept = None;
        }
    }
}

fn say(order: &Order, kept: &mut Option<(PathBuf, usize, Maker)>, held: &mut Option<Playing>) {
    if order.words.is_empty() {
        *kept = None;
        return;
    }
    // read each time: the list may have changed since the last words
    if let Ok(db) = Db::open() {
        pron::set_own(pron::load(Some(&db), None));
    }
    // another voice may have other sounds: it is loaded anew
    let pick = voice::pick();
    if kept.as_ref().is_none_or(|(folder, voice, _)| *folder != order.folder || *voice != pick) {
        // a missing file is shown in the window's settings; here there is just no sound
        *kept = maker::load(&order.folder, pick).ok().map(|m| (order.folder.clone(), pick, m));
    }
    let Some((_, _, made)) = kept.as_mut() else { return };
    let list: Vec<Sentence> = chunks::sentences(&order.words)
        .into_iter()
        .map(|s| {
            let from = s.as_ptr() as usize - order.words.as_ptr() as usize;
            Sentence { block: 0, whole: order.words.as_str(), from, to: from + s.len() }
        })
        .collect();
    let (mut samples, mut at) = (Vec::new(), 0);
    while at < list.len() {
        let Ok(chunk) = made.make(&list, at, voice::speed()) else { break };
        at = chunk.end.max(at + 1);
        samples.extend_from_slice(&chunk.samples);
    }
    if samples.is_empty() || order.turn != TURN.load(Ordering::Relaxed) {
        return;
    }
    let sound = Playing(wav(&samples, voice::volume() / 100.0));
    if play(&sound.0).is_ok() {
        *held = Some(sound);
    }
}
