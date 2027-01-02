//! The marks on another app's own page while its text is read: see-through windows that clicks pass through, laid over
//! the sentence and the word. A thread asks UI Automation where they are (again and again, so they follow a scroll);
//! the window thread places the marks. Apps that tell no text places get none.

use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::Duration;

use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetUBound, SafeArrayUnaccessData};
use windows::Win32::UI::Accessibility::{IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::buttons::note;
use crate::glide::{self, Glide};

mod follow;
use follow::{from_start_of, list_number, nth, same_word, title, Carried};

/// Posted to the window with the boxed marks in `lparam`.
pub const WM_MARKS: u32 = WM_APP + 4;
const LOOK: Duration = Duration::from_millis(150);
/// The most windows of one kind.
const MOST: usize = 100;
/// More earlier occurrences of a word than this are not stepped over one by one: a longer piece is searched first.
const FEW: usize = 20;
/// The most of that longer piece, in bytes.
const ANCHOR: usize = 80;
/// The kinds of mark: the sentence, then the word in the three `Highlight` looks.
const SENTENCE: usize = 0;
const SOFT: usize = 1;
const STRONG: usize = 2;
const UNDERLINE: usize = 3;
/// Class, colour (0x00BBGGRR) and how solid, per kind.
const KINDS: [(PCWSTR, u32, u8); 4] = [(w!("rsb2d-mark-sentence"), 0x00e8864f, 45), (w!("rsb2d-mark-soft"), 0x0000c4ff, 90), (w!("rsb2d-mark-strong"), 0x0000c4ff, 160), (w!("rsb2d-mark-line"), 0x00008cff, 235)];

/// Where the text being read came from: its range in the other app, and that app's window.
pub struct Source {
    pub range: IUIAutomationTextRange,
    pub window: isize,
}

// SAFETY: UI Automation's client objects are free-threaded, and the mark thread keeps the multithreaded apartment alive
unsafe impl Send for Source {}

/// What is being read, in bytes of the taken text; `way` is the `Highlight` choice (0 soft, 1 underline, 2 strong).
#[derive(Clone, Copy)]
pub struct Spot {
    pub sentence: (usize, usize),
    pub word: Option<(usize, usize)>,
    pub way: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct Area {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Copy, PartialEq)]
struct Mark {
    kind: usize,
    at: Area,
}

enum Order {
    /// The last: more of the same reading (the next screen).
    Take(Source, String, bool),
    Show(Option<Spot>),
    Forget,
}

static ORDERS: OnceLock<Sender<Order>> = OnceLock::new();

fn order(o: Order) {
    // without the thread there are no marks; the reading goes on
    if let Some(to) = ORDERS.get() {
        let _ = to.send(o);
    }
}

/// `text` has been taken from `source` and will be read.
pub fn take(source: Source, text: String, more: bool) {
    order(Order::Take(source, text, more));
}

/// The text being read has no place in another app.
pub fn forget() {
    order(Order::Forget);
}

/// Marks `spot`; None takes the marks away.
pub fn show(spot: Option<Spot>) {
    order(Order::Show(spot));
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Makes the window classes and starts the thread that finds the places.
pub fn start(main: HWND) {
    let Ok(inst) = (unsafe { GetModuleHandleW(None) }) else { return };
    for (class, colour, _) in KINDS {
        // SAFETY: constant names; the brush lives as long as the class
        unsafe {
            let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc), hInstance: inst.into(), hbrBackground: CreateSolidBrush(COLORREF(colour)), lpszClassName: class, ..Default::default() };
            RegisterClassExW(&wc);
        }
    }
    let (to, from) = mpsc::channel();
    if ORDERS.set(to).is_ok() {
        let main = main.0 as isize;
        std::thread::spawn(move || watch(main, &from));
    }
}

fn watch(main: isize, orders: &Receiver<Order>) {
    // SAFETY: this thread has no apartment yet; it keeps this one until the program ends
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let mut read: Option<Read> = None;
    let mut spot = None;
    let mut shown: Vec<Mark> = Vec::new();
    let mut carried = Carried::new();
    loop {
        let wait = follow::wait(read.as_ref());
        let mut next = match orders.recv_timeout(wait) {
            Ok(o) => Some(o),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let told = next.is_some();
        // only the latest counts
        while let Some(o) = next {
            match o {
                Order::Take(source, text, more) => {
                    // the next screen keeps the first tab's title: the user may have left it
                    let first = read.take().filter(|_| more).map(|r| r.title);
                    read = Read::new(source, text, first);
                }
                Order::Show(s) => spot = s,
                Order::Forget => read = None,
            }
            next = orders.try_recv().ok();
        }
        let marks = carried.step(&mut read, spot, told);
        if marks != shown {
            shown.clone_from(&marks);
            let raw = Box::into_raw(Box::new(marks));
            if unsafe { PostMessageW(Some(HWND(main as *mut core::ffi::c_void)), WM_MARKS, WPARAM(0), LPARAM(raw as isize)) }.is_err() {
                // SAFETY: not delivered, so still ours
                drop(unsafe { Box::from_raw(raw) });
            }
        }
    }
}

/// The screen rectangles of a range, one per line; none while it is out of sight.
pub fn rects(range: &IUIAutomationTextRange) -> Vec<(f64, f64, f64, f64)> {
    let Ok(array) = (unsafe { range.GetBoundingRectangles() }) else { return Vec::new() };
    let mut out = Vec::new();
    // SAFETY: a one-dimensional array of doubles (left, top, width, height), ours to destroy
    unsafe {
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        if let Ok(last) = SafeArrayGetUBound(array, 1) {
            if last >= 3 && SafeArrayAccessData(array, &mut data).is_ok() {
                let all = std::slice::from_raw_parts(data.cast::<f64>(), last as usize + 1);
                out = all.chunks_exact(4).map(|r| (r[0], r[1], r[2], r[3])).collect();
                let _ = SafeArrayUnaccessData(array);
            }
        }
        let _ = SafeArrayDestroy(array);
    }
    out
}

/// The text being read and what was found of it so far.
struct Read {
    source: Source,
    text: String,
    /// A byte of the text, and the source from that place on: words are looked for forwards from here.
    cursor: (usize, IUIAutomationTextRange),
    /// The cursor as it was at each sentence found, in text order: going back starts there, not at the top.
    kept: Vec<(usize, IUIAutomationTextRange)>,
    sentence: Option<((usize, usize), Option<IUIAutomationTextRange>)>,
    word: Option<((usize, usize), Option<IUIAutomationTextRange>)>,
    /// The first word of the sentence, as found with it: a second search for it at times fails.
    first: Option<((usize, usize), IUIAutomationTextRange)>,
    /// The last sentence was in sight: the next one is scrolled to.
    seen: bool,
    glide: Glide,
    /// What was being said when the user scrolled: the page is left alone until the reading has moved on.
    left_at: Option<Spot>,
    /// The page is to be brought back to the reading after that scroll.
    back: bool,
    /// Whether the sentence and the word were marked at the last look.
    had: (bool, bool),
    /// The browser window's title when the text was taken: another one = another tab.
    title: String,
}

impl Read {
    fn new(source: Source, text: String, first: Option<String>) -> Option<Read> {
        let from = unsafe { source.range.Clone() }.ok()?;
        let title = first.unwrap_or_else(|| title(source.window));
        note(&format!("mark window: browser title {title:?}"));
        Some(Read { title, source, text, cursor: (0, from), kept: Vec::new(), first: None, sentence: None, word: None, seen: false, glide: Glide::default(), left_at: None, back: false, had: (false, false) })
    }

    /// The range of the bytes `from..to`: UI Automation has no offsets, so it is the same occurrence of those letters.
    fn locate(&mut self, from: usize, to: usize) -> Option<IUIAutomationTextRange> {
        if from < self.cursor.0 {
            self.cursor = match self.kept.iter().rev().find(|k| k.0 <= from) {
                Some((at, range)) => (*at, unsafe { range.Clone() }.ok()?),
                None => (0, unsafe { self.source.range.Clone() }.ok()?),
            };
        }
        let wanted = self.text.get(from..to).filter(|w| !w.is_empty())?;
        let before = self.text.get(self.cursor.0..from)?.matches(wanted).count();
        // a common word far ahead: one search for a longer piece beats a call to the app per occurrence
        let near = if before > FEW { self.far(from, wanted) } else { None };
        let (rest, found) = match near {
            Some(near) => near,
            // a browser's search at times does not find what its own text holds: then by counting characters
            None => nth(&self.cursor.1, wanted, before).or_else(|| self.counted(wanted, before))?,
        };
        self.cursor = (from, rest);
        Some(found)
    }

    /// As `nth` from the cursor, without the app's search: the place is counted out in the text of the source, moved to
    /// character by character, and taken only when the letters there are the wanted ones.
    fn counted(&self, wanted: &str, before: usize) -> Option<(IUIAutomationTextRange, IUIAutomationTextRange)> {
        let source = &self.source.range;
        let text = |r: &IUIAutomationTextRange| unsafe { r.GetText(-1) }.ok().map(|t| t.to_string());
        // from the start of the source to where `to` begins
        let head = |to: &IUIAutomationTextRange| unsafe {
            let head = source.Clone().ok()?;
            head.MoveEndpointByRange(TextPatternRangeEndpoint_End, to, TextPatternRangeEndpoint_Start).ok()?;
            text(&head)
        };
        let all = text(source)?;
        let done = head(&self.cursor.1)?.len();
        let Some((at, _)) = all.get(done..)?.match_indices(wanted).nth(before) else {
            note(&format!("mark: not in the page's text: {wanted:?}, {before} before"));
            return None;
        };
        let goal = all.get(..done + at)?.chars().count() as i32;
        let mut count = goal;
        for _ in 0..4 {
            let found = unsafe {
                let found = source.Clone().ok()?;
                found.MoveEndpointByRange(TextPatternRangeEndpoint_End, source, TextPatternRangeEndpoint_Start).ok()?;
                found.Move(TextUnit_Character, count).ok()?;
                found.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, wanted.chars().count() as i32).ok()?;
                found
            };
            if text(&found)? == wanted {
                let rest = unsafe { source.Clone() }.ok()?;
                unsafe { rest.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &found, TextPatternRangeEndpoint_Start) }.ok()?;
                return Some((rest, found));
            }
            // line ends may count differently: set right by what is before the place reached
            let off = goal - head(&found)?.chars().count() as i32;
            if off == 0 {
                break;
            }
            count += off;
        }
        note("mark: counting missed");
        None
    }

    /// `wanted` at byte `from`, found by the longer piece of its line that begins there. None: no such piece, or not found.
    fn far(&self, from: usize, wanted: &str) -> Option<(IUIAutomationTextRange, IUIAutomationTextRange)> {
        let line = self.text.get(from..)?.split(['\n', '\r']).next()?;
        let mut end = line.len().min(ANCHOR);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        let long = &line[..end];
        if long.len() <= wanted.len() {
            return None;
        }
        // counted as the app steps, one after the end of the other: a piece that overlaps itself may not begin at `from` (R61)
        let at = from - self.cursor.0;
        let before = self.text.get(self.cursor.0..)?.match_indices(long).take(FEW + 1).position(|(k, _)| k == at)?;
        let (rest, found) = nth(&self.cursor.1, long, before)?;
        let word = unsafe { found.FindText(&BSTR::from(wanted), false, false) }.ok()?;
        Some((rest, word))
    }

    /// From the first word of the sentence to its last one (line breaks inside cannot be searched for).
    fn whole(&mut self, from: usize, to: usize) -> Option<IUIAutomationTextRange> {
        let sentence = self.text.get(from..to)?;
        let mut words = sentence.split(|c: char| c.is_whitespace()).filter(|w| !w.is_empty());
        let mut first = words.next()?;
        // a browser draws a list's number and leaves it out of its text
        if list_number(&self.text, from + (first.as_ptr() as usize - sentence.as_ptr() as usize), first) {
            first = words.next().unwrap_or(first);
        }
        let last = words.next_back().unwrap_or(first);
        let at = |word: &str| from + (word.as_ptr() as usize - sentence.as_ptr() as usize);
        let (first, first_end, last, last_end) = (at(first), at(first) + first.len(), at(last), at(last) + last.len());
        self.first = None;
        let start = self.locate(first, first_end)?;
        self.first = unsafe { start.Clone() }.ok().map(|r| ((first, first_end), r));
        let back = (self.cursor.0, unsafe { self.cursor.1.Clone() }.ok()?);
        if self.kept.last().is_none_or(|k| k.0 < back.0) {
            if let Ok(range) = unsafe { back.1.Clone() } {
                self.kept.push((back.0, range));
            }
        }
        let end = self.locate(last, last_end)?;
        // the words of this sentence come next: look from its start again
        self.cursor = back;
        unsafe { start.MoveEndpointByRange(TextPatternRangeEndpoint_End, &end, TextPatternRangeEndpoint_End) }.ok()?;
        Some(start)
    }

    fn marks(&mut self, spot: Spot) -> Vec<Mark> {
        let fresh = self.sentence.as_ref().is_none_or(|(at, _)| *at != spot.sentence);
        if fresh {
            let mut found = self.whole(spot.sentence.0, spot.sentence.1);
            // the page changed under us, or the search lost its place: once more from the top, or no later one is found
            if found.is_none() {
                if let Ok(all) = unsafe { self.source.range.Clone() } {
                    self.cursor = (0, all);
                    self.kept.clear();
                    found = self.whole(spot.sentence.0, spot.sentence.1);
                }
            }
            let mut scrolled = "";
            if let Some(range) = found.as_ref().filter(|r| self.seen && !glide::held() && rects(r).is_empty()) {
                // an app that cannot scroll leaves the sentence unmarked
                scrolled = if unsafe { range.ScrollIntoView(true) }.is_ok() { ", scrolled" } else { ", scroll refused" };
            }
            let told = found.as_ref().map_or_else(|| "not found".to_owned(), |r| self.where_is(r));
            note(&format!("mark sentence {} bytes: {told}{scrolled}", spot.sentence.1.saturating_sub(spot.sentence.0)));
            self.sentence = Some((spot.sentence, found));
        }
        if let Some(word) = spot.word {
            if self.word.as_ref().is_none_or(|(at, _)| *at != word) {
                let number = self.text.get(word.0..word.1).is_some_and(|w| list_number(&self.text, word.0, w));
                // not searched for: a like number further down would take the search past the text
                let mut found = if number { None } else { same_word(&self.first, word).or_else(|| self.locate(word.0, word.1)) };
                if found.is_none() && !number {
                    let again = match &self.sentence {
                        Some((at, Some(sentence))) if word.0 >= at.0 => from_start_of(&self.source.range, sentence).map(|rest| (at.0, rest)),
                        _ => None,
                    };
                    if let Some(cursor) = again {
                        self.cursor = cursor;
                        found = self.locate(word.0, word.1);
                        note(if found.is_some() { "mark word: found from the sentence" } else { "mark word: not in its sentence either" });
                    }
                }
                // a sentence that runs past the edge of the window: its later words are scrolled to as they come
                if let Some(range) = found.as_ref().filter(|r| self.seen && !glide::held() && rects(r).is_empty()) {
                    let _ = unsafe { range.ScrollIntoView(true) };
                }
                // only a word that gets no mark is noted
                let lines = found.as_ref().map(|r| rects(r));
                if lines.as_ref().is_none_or(|l| l.iter().all(|line| self.elsewhere(line))) {
                    let told = found.as_ref().map_or_else(|| "not found".to_owned(), |r| self.where_is(r));
                    note(&format!("mark word: {told}"));
                }
                self.word = Some((word, found));
            }
        }
        let mut out = Vec::new();
        if let Some((_, Some(range))) = &self.sentence {
            let lines = rects(range);
            self.seen = !lines.is_empty();
            // `Underline`: only the word is lined; the sentence only when the voice gives no word times
            if spot.way != 1 {
                self.add(&mut out, SENTENCE, &lines);
            } else if spot.word.is_none() {
                self.add(&mut out, UNDERLINE, &lines);
            }
        }
        if let (Some(_), Some((_, Some(range)))) = (spot.word, &self.word) {
            let lines = rects(range);
            // a sentence that was not found: the word tells whether the reading is in sight
            if !matches!(self.sentence, Some((_, Some(_)))) {
                self.seen = !lines.is_empty();
            }
            let kind = match spot.way {
                1 => UNDERLINE,
                2 => STRONG,
                _ => SOFT,
            };
            self.add(&mut out, kind, &lines);
        }
        self.note_gone(spot, &out);
        out
    }

    /// For `walk.txt`: a mark that was there and is not: no place told (0 lines), covered, or not found at all.
    fn note_gone(&mut self, spot: Spot, out: &[Mark]) {
        let has = (out.iter().any(|m| m.kind == SENTENCE), out.iter().any(|m| m.kind != SENTENCE));
        if (self.had.0 && !has.0) || (self.had.1 && !has.1 && spot.word.is_some()) {
            let told = |f: &Option<((usize, usize), Option<IUIAutomationTextRange>)>| f.as_ref().and_then(|f| f.1.as_ref()).map_or_else(|| "not found".to_owned(), |r| self.where_is(r));
            let after = if self.left_at.is_some() { ", after your scroll" } else { "" };
            note(&format!("mark gone: sentence {}; word {}{after}", told(&self.sentence), told(&self.word)));
        }
        self.had = has;
    }

    /// True = another window is in front of the middle of this rectangle.
    fn elsewhere(&self, &(left, top, width, height): &(f64, f64, f64, f64)) -> bool {
        let middle = POINT { x: (left + width / 2.0) as i32, y: (top + height / 2.0) as i32 };
        // the marks themselves let the point through
        let there = unsafe { GetAncestor(WindowFromPoint(middle), GA_ROOT) };
        self.source.window != 0 && there.0 as isize != self.source.window
    }

    /// For `walk.txt`: the lines of `range`, how many another window covers, and how far down the window the lowest ends.
    fn where_is(&self, range: &IUIAutomationTextRange) -> String {
        let lines = rects(range);
        let covered = lines.iter().filter(|line| self.elsewhere(line)).count();
        let mut window = RECT::default();
        let known = unsafe { GetWindowRect(HWND(self.source.window as *mut core::ffi::c_void), &mut window) }.is_ok() && window.bottom > window.top;
        let low = lines.iter().map(|l| l.1 + l.3).reduce(f64::max).filter(|_| known);
        let low = low.map_or_else(String::new, |low| format!(", ends {:.0} % down", (low - f64::from(window.top)) * 100.0 / f64::from(window.bottom - window.top)));
        format!("{} lines, {covered} covered{low}", lines.len())
    }

    /// The marks of the rectangles that the source's window shows (not covered by another window).
    fn add(&self, out: &mut Vec<Mark>, kind: usize, lines: &[(f64, f64, f64, f64)]) {
        for &(left, top, width, height) in lines.iter().take(MOST) {
            if width < 1.0 || height < 1.0 {
                continue;
            }
            if self.elsewhere(&(left, top, width, height)) {
                continue;
            }
            let mut at = Area { left: left as i32, top: top as i32, width: width as i32, height: height as i32 };
            if kind == UNDERLINE {
                // thin: 1 pixel on small text, 2 on large
                let thick = (at.height / 16).clamp(1, 2);
                at.top += at.height - thick;
                at.height = thick;
            }
            out.push(Mark { kind, at });
        }
    }
}

thread_local! {
    /// The mark windows made so far, per kind: used again and again.
    static POOL: RefCell<[Vec<HWND>; 4]> = const { RefCell::new([Vec::new(), Vec::new(), Vec::new(), Vec::new()]) };
}

fn make(kind: usize) -> Option<HWND> {
    let (class, _, solid) = KINDS[kind];
    let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    // SAFETY: a class registered by `start`
    unsafe {
        let inst = GetModuleHandleW(None).ok()?;
        let window = CreateWindowExW(style, class, w!("rsb2d mark"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None).ok()?;
        SetLayeredWindowAttributes(window, COLORREF(0), solid, LWA_ALPHA).ok()?;
        Some(window)
    }
}

/// `WM_MARKS`: puts the mark windows where the marks are, hides the others.
pub fn apply(lp: LPARAM) {
    // SAFETY: posted by `watch` with a box that is now ours
    let marks = unsafe { Box::from_raw(lp.0 as *mut Vec<Mark>) };
    POOL.with(|pool| {
        let Ok(mut pool) = pool.try_borrow_mut() else { return };
        for (kind, windows) in pool.iter_mut().enumerate() {
            let mut used = 0;
            for mark in marks.iter().filter(|m| m.kind == kind) {
                if used == windows.len() {
                    let Some(window) = make(kind) else { break };
                    windows.push(window);
                }
                let at = mark.at;
                // a failed move leaves one mark where it was until the next word
                let _ = unsafe { SetWindowPos(windows[used], Some(HWND_TOPMOST), at.left, at.top, at.width, at.height, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
                used += 1;
            }
            for window in windows.iter().skip(used) {
                let _ = unsafe { ShowWindow(*window, SW_HIDE) };
            }
        }
    });
}
