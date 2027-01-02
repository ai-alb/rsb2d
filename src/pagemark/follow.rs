//! How the mark thread follows the reading: the page is glided to it, a scroll by the user comes first, and the marks
//! ride along with a glide. Also the small searches and the tab's title.

use std::time::{Duration, Instant};

use windows::core::BSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Accessibility::{IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowRect, GetWindowTextW};

use super::{rects, Mark, Read, Spot, LOOK};
use crate::buttons::note;
use crate::glide;

/// Between the steps of a glide: under the 16 ms tick of Windows, so each tick is one step.
const GLIDE: Duration = Duration::from_millis(10);
/// Between looks while the user scrolls, so that the marks keep up with the page.
const HELD: Duration = Duration::from_millis(40);
/// For this long after the user's scroll, each move of the first mark goes to `walk.txt`.
const WATCHED: u64 = 4000;

/// The occurrence of `wanted` after `before` others in `from`: `from` cut to begin there, and the occurrence itself.
pub fn nth(from: &IUIAutomationTextRange, wanted: &str, before: usize) -> Option<(IUIAutomationTextRange, IUIAutomationTextRange)> {
    let wanted = BSTR::from(wanted);
    let rest = unsafe { from.Clone() }.ok()?;
    for _ in 0..before {
        let found = unsafe { rest.FindText(&wanted, false, false) }.ok()?;
        unsafe { rest.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &found, TextPatternRangeEndpoint_End) }.ok()?;
    }
    let found = unsafe { rest.FindText(&wanted, false, false) }.ok()?;
    unsafe { rest.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &found, TextPatternRangeEndpoint_Start) }.ok()?;
    Some((rest, found))
}

/// `source` from where `at` begins: a word is looked for again from its sentence when the saved place is past it.
pub fn from_start_of(source: &IUIAutomationTextRange, at: &IUIAutomationTextRange) -> Option<IUIAutomationTextRange> {
    let rest = unsafe { source.Clone() }.ok()?;
    unsafe { rest.MoveEndpointByRange(TextPatternRangeEndpoint_Start, at, TextPatternRangeEndpoint_Start) }.ok()?;
    Some(rest)
}

/// True = `found` lies wholly in `sentence` (or the app does not say).
fn inside(found: &IUIAutomationTextRange, sentence: &IUIAutomationTextRange) -> bool {
    let starts = unsafe { found.CompareEndpoints(TextPatternRangeEndpoint_Start, sentence, TextPatternRangeEndpoint_Start) };
    let ends = unsafe { found.CompareEndpoints(TextPatternRangeEndpoint_End, sentence, TextPatternRangeEndpoint_End) };
    starts.map_or(true, |by| by >= 0) && ends.map_or(true, |by| by <= 0)
}

/// True = the range found for a sentence of `bytes` is not far longer than it: a longer one has its end at a later
/// occurrence of the last word. The room over is for parts of the page that are not read.
pub fn fits(range: &IUIAutomationTextRange, bytes: usize) -> bool {
    let most = bytes * 2 + 40;
    let Ok(text) = (unsafe { range.GetText(-1) }) else { return true };
    let long = text.to_string().chars().count();
    if long > most {
        note(&format!("mark sentence: too long, {long} for {bytes} bytes"));
    }
    long <= most
}

/// The range kept for a word, when `word` is that word.
pub fn same_word(kept: &Option<((usize, usize), IUIAutomationTextRange)>, word: (usize, usize)) -> Option<IUIAutomationTextRange> {
    let (at, range) = kept.as_ref()?;
    if word.0 != at.0 || word.1 > at.1 {
        return None;
    }
    unsafe { range.Clone() }.ok()
}

/// `1.` to `99.` opening a line of `text` at byte `at`.
pub fn list_number(text: &str, at: usize, word: &str) -> bool {
    let digits = word.strip_suffix('.').is_some_and(|n| (1..=2).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()));
    digits && text.get(..at).is_some_and(|head| {
        let head = head.trim_end_matches([' ', '\t']);
        head.is_empty() || head.ends_with(['\n', '\r'])
    })
}

/// A browser window's title, which names the tab shown. Empty for other apps: theirs change for other reasons.
pub fn title(window: isize) -> String {
    let window = HWND(window as *mut core::ffi::c_void);
    let mut class = [0u16; 64];
    // SAFETY: both calls write no more than the buffer they are given
    let n = unsafe { GetClassNameW(window, &mut class) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..n.min(class.len())]);
    if class != "Chrome_WidgetWin_1" && class != "MozillaWindowClass" {
        return String::new();
    }
    let mut text = [0u16; 512];
    let n = unsafe { GetWindowTextW(window, &mut text) }.max(0) as usize;
    String::from_utf16_lossy(&text[..n.min(text.len())])
}

/// How long the mark thread waits for an order.
pub fn wait(read: Option<&Read>) -> Duration {
    if read.is_some_and(|r| r.glide.busy()) {
        GLIDE
    } else if glide::held() {
        HELD
    } else {
        LOOK
    }
}

/// The marks as last looked up, when, and how far a glide had moved then.
pub struct Carried {
    base: Vec<Mark>,
    looked: Instant,
    moved: i32,
    /// Another tab was shown at the last turn.
    away: bool,
    /// The top of the first mark as last noted after a scroll.
    noted: Option<i32>,
}

impl Carried {
    pub fn new() -> Carried {
        Carried { base: Vec::new(), looked: Instant::now(), moved: 0, away: false, noted: None }
    }

    /// One turn of the mark thread: the marks to show now. `told`: an order came in.
    pub fn step(&mut self, read: &mut Option<Read>, spot: Option<Spot>, told: bool) -> Vec<Mark> {
        // another tab is shown: no marks over it, and nothing scrolls
        let now = read.as_ref().filter(|r| !r.title.is_empty()).map(|r| title(r.source.window));
        let away = read.as_ref().zip(now.as_ref()).is_some_and(|(r, now)| *now != r.title);
        if away != self.away {
            self.away = away;
            note(&format!("mark tab: {}, title {:?}", if away { "another" } else { "back" }, now.unwrap_or_default()));
        }
        if away {
            if let Some(read) = read.as_mut() {
                read.glide.stop();
            }
            self.base.clear();
            return Vec::new();
        }
        if glide::held() {
            if let Some(read) = read.as_mut() {
                read.user_took_over(spot);
            }
        }
        let busy = read.as_mut().is_some_and(|r| r.glide.tick());
        // while gliding the marks are moved along, and looked up only now and then: a look takes long
        if told || !busy || self.looked.elapsed() >= LOOK {
            let began = Instant::now();
            self.base = match (read.as_mut(), spot) {
                (Some(read), Some(spot)) => read.marks(spot),
                _ => Vec::new(),
            };
            let off = read.as_ref().map_or(0, |r| r.glide.correction());
            self.base.iter_mut().for_each(|m| m.at.top += off);
            self.moved = read.as_ref().map_or(0, |r| r.glide.moved());
            self.looked = Instant::now();
            self.note_scroll(began.elapsed());
        }
        if let (Some(read), Some(spot)) = (read.as_mut(), spot) {
            if !glide::held() {
                read.follow(spot);
            }
        }
        let since = read.as_ref().map_or(0, |r| r.glide.moved()) - self.moved;
        let mut marks = self.base.clone();
        marks.iter_mut().for_each(|m| m.at.top -= since);
        marks
    }

    /// For `walk.txt`: how late the page tells its new places after a scroll, and how long a look takes.
    fn note_scroll(&mut self, took: Duration) {
        let Some(after) = glide::since_scroll().filter(|ms| *ms < WATCHED) else {
            self.noted = None;
            return;
        };
        let top = self.base.first().map(|m| m.at.top);
        if top != self.noted {
            self.noted = top;
            note(&format!("mark scroll: {after} ms after, top {top:?}, look {} ms", took.as_millis()));
        }
    }
}

impl Read {
    /// The range of `word`. A browser's search at times misses the near occurrence and gives a later one: a word of the
    /// sentence is taken only from inside it, and looked for once more from the sentence's start.
    pub fn find_word(&mut self, word: (usize, usize)) -> Option<IUIAutomationTextRange> {
        let sentence = match &self.sentence {
            Some((at, Some(range))) if word.0 >= at.0 && word.1 <= at.1 => unsafe { range.Clone() }.ok().map(|r| (at.0, r)),
            _ => None,
        };
        let ours = |found: &IUIAutomationTextRange| sentence.as_ref().is_none_or(|(_, s)| inside(found, s));
        let found = same_word(&self.first, word).or_else(|| self.locate(word.0, word.1)).filter(ours);
        if found.is_some() {
            return found;
        }
        let (at, range) = sentence.as_ref()?;
        self.cursor = (*at, from_start_of(&self.source.range, range)?);
        let found = self.locate(word.0, word.1).filter(ours);
        if found.is_some() {
            note("mark word: found from the sentence");
        } else {
            note("mark word: not in its sentence");
            // the search may have moved past the sentence: the next word is looked for from its start
            self.cursor = (*at, from_start_of(&self.source.range, range)?);
        }
        found
    }

    fn user_took_over(&mut self, spot: Option<Spot>) {
        self.glide.stop();
        self.back = false;
        if self.left_at.is_none() {
            self.left_at = spot;
        }
    }

    /// Keeps the word being said, or its sentence's first line, near the middle.
    fn follow(&mut self, spot: Spot) {
        if let Some(left) = self.left_at {
            // paused: stays where the user put it
            if left.word == spot.word && left.sentence == spot.sentence {
                return;
            }
            self.left_at = None;
            self.back = true;
        }
        let found = [&self.word, &self.sentence].into_iter().filter_map(|f| f.as_ref().and_then(|f| f.1.as_ref()));
        let Some(range) = found.clone().find(|r| !rects(r).is_empty()).or_else(|| found.clone().next()) else { return };
        if rects(range).is_empty() {
            // out of sight: after the user's scroll it is fetched back (an app that refuses is not asked again), else it
            // was never in view
            if self.back && unsafe { range.ScrollIntoView(true) }.is_err() {
                self.back = false;
            }
            return;
        }
        let mut window = RECT::default();
        if unsafe { GetWindowRect(HWND(self.source.window as *mut core::ffi::c_void), &mut window) }.is_err() {
            return;
        }
        self.glide.aim(range, (window.bottom - window.top) / 2, self.back);
        self.back = false;
    }
}
