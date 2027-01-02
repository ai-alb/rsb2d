//! Follows the reading on another app's page (user): once the reading has come down to the middle of the scrolling box,
//! each new line is glided up to that place, one line at a time, well clear of what a page lays over its bottom (a
//! typing box). The move is `rsb`'s wheel glide: aimed once, then run by the clock, as the page tells its places too late
//! to steer by. A scroll by the user wins; the reading is followed again a while after it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationScrollPattern, IUIAutomationTextRange, UIA_ScrollPatternId};

use crate::buttons::note;
use crate::pagemark::rects;

/// Where the middle of the line is held, as a share of the box's height from its top.
const HOLD: f64 = 0.52;
/// A line this share of its own height below that place starts a glide: the next line does, a word's small rise does not.
const NEXT: f64 = 0.5;
/// After a scroll by the user, a line above this share is brought down again too.
const HIGH: f64 = 0.15;
/// Share of the remaining distance closed per second, as `rsb`.
const RATE: f64 = 4.0;
/// The glide ends when this close to the target, in pixels.
const SNAP: f64 = 0.5;
/// After the last step, until the page tells its new places.
const SETTLE_MS: u128 = 250;
/// How long after the user's last scroll the reading is not followed.
const WAIT_MS: u64 = 2000;
/// `SetScrollPercent`: this direction is left as it is (`UIA_ScrollPatternNoScroll`).
const LEFT_AS_IS: f64 = -1.0;

/// When the user last scrolled, in milliseconds of `now` (0 = never).
static SCROLLED: AtomicU64 = AtomicU64::new(0);

fn now() -> u64 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// The user turned the wheel or pressed a key that scrolls.
pub fn user_scrolled() {
    SCROLLED.store(now(), Ordering::Relaxed);
}

/// True = the user scrolled a moment ago: nothing of ours moves the page.
pub fn held() -> bool {
    let at = SCROLLED.load(Ordering::Relaxed);
    at != 0 && now().saturating_sub(at) < WAIT_MS
}

/// Milliseconds since the user last scrolled; None = never.
pub fn since_scroll() -> Option<u64> {
    let at = SCROLLED.load(Ordering::Relaxed);
    (at != 0).then(|| now().saturating_sub(at))
}

/// Waits out the user's scroll. False = `go_on` said no in the meantime.
pub fn wait_out(go_on: impl Fn() -> bool) -> bool {
    while held() && go_on() {
        std::thread::sleep(Duration::from_millis(50));
    }
    go_on()
}

type Scroller = (IUIAutomationScrollPattern, IUIAutomationElement);

/// One move under way.
struct Run {
    /// The scroll percent at the start, and the pixels that 100 percent stand for.
    at: f64,
    hidden: f64,
    /// Pixels to move (down = negative), moved so far, and last told to the page.
    target: f64,
    pos: f64,
    sent: f64,
    /// The range aimed by and where its first line was: tells how far the page's places lag.
    anchor: IUIAutomationTextRange,
    anchor_top: f64,
    last: Instant,
    done: Option<Instant>,
    /// For `walk.txt`: steps told to the page and the longest wait between two looks, in milliseconds.
    steps: u32,
    longest: u128,
}

#[derive(Default)]
pub struct Glide {
    /// Looked for once: None inside = the app has none.
    scroller: Option<Option<Scroller>>,
    run: Option<Run>,
}

/// The nearest box round `range` that scrolls up and down and is at least `least` pixels high.
fn scroller(range: &IUIAutomationTextRange, least: i32) -> Option<Scroller> {
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let walker = uia.RawViewWalker().ok()?;
        let mut element = range.GetEnclosingElement().ok()?;
        for _ in 0..64 {
            if let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId) {
                let high = element.CurrentBoundingRectangle().map_or(0, |r| r.bottom - r.top);
                if high >= least && pattern.CurrentVerticallyScrollable().is_ok_and(|b| b.as_bool()) {
                    return Some((pattern, element));
                }
            }
            element = walker.GetParentElement(&element).ok()?;
        }
        None
    }
}

impl Glide {
    /// A move is under way, or the page has not yet caught up with it.
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// Pixels moved up by the move under way.
    pub fn moved(&self) -> i32 {
        self.run.as_ref().map_or(0, |r| r.sent as i32)
    }

    pub fn stop(&mut self) {
        self.run = None;
    }

    /// What to add to a place the page tells during a move, to get where it is on the screen.
    pub fn correction(&self) -> i32 {
        let Some(run) = &self.run else { return 0 };
        rects(&run.anchor).first().map_or(0, |line| (run.anchor_top - run.sent - line.1).round() as i32)
    }

    /// Aims a move that holds the first line of `range` near the middle. `least`: the smallest height of a box worth
    /// scrolling. `either`: a line near the top is brought down too (after the user's own scroll).
    pub fn aim(&mut self, range: &IUIAutomationTextRange, least: i32, either: bool) {
        if self.run.is_some() {
            return;
        }
        let Some((_, top, _, height)) = rects(range).first().copied() else { return };
        let found = self.scroller.get_or_insert_with(|| {
            let found = scroller(range, least);
            if found.is_none() {
                note("glide: no scrolling box");
            }
            found
        });
        let Some((pattern, element)) = found else { return };
        self.run = plan(pattern, element, range, top, height, either);
    }

    /// Runs the move by the clock. True = still busy.
    pub fn tick(&mut self) -> bool {
        let (Some(run), Some(Some((pattern, _)))) = (self.run.as_mut(), self.scroller.as_ref()) else { return false };
        if let Some(done) = run.done {
            if done.elapsed().as_millis() >= SETTLE_MS {
                note(&format!("glide: {:.0} px, {} steps, longest wait {} ms", run.sent, run.steps, run.longest));
                self.run = None;
            }
            return self.run.is_some();
        }
        let gap = run.last.elapsed();
        run.last = Instant::now();
        run.longest = run.longest.max(gap.as_millis());
        let rest = run.target - run.pos;
        if rest.abs() < SNAP {
            run.pos = run.target;
            run.done = Some(Instant::now());
        } else {
            run.pos += rest * (1.0 - (-RATE * gap.as_secs_f64().min(0.05)).exp());
        }
        // whole pixels only: the lines do not shimmer
        let whole = run.pos.round();
        if whole != run.sent {
            let percent = (run.at + whole * 100.0 / run.hidden).clamp(0.0, 100.0);
            if unsafe { pattern.SetScrollPercent(LEFT_AS_IS, percent) }.is_err() {
                note("glide: scroll refused");
                self.run = None;
                return false;
            }
            run.sent = whole;
            run.steps += 1;
        }
        true
    }
}

fn plan(pattern: &IUIAutomationScrollPattern, element: &IUIAutomationElement, range: &IUIAutomationTextRange, top: f64, height: f64, either: bool) -> Option<Run> {
    unsafe {
        let r = element.CurrentBoundingRectangle().ok()?;
        let (box_top, high) = (f64::from(r.top), f64::from(r.bottom - r.top));
        let middle = top + height / 2.0;
        let share = (middle - box_top) / high;
        let below = middle - box_top - HOLD * high > NEXT * height;
        let wanted = if either { share < HIGH || below } else { below && share <= 1.0 };
        if !wanted {
            return None;
        }
        let (at, view) = (pattern.CurrentVerticalScrollPercent().ok()?, pattern.CurrentVerticalViewSize().ok()?);
        if !(0.0..=100.0).contains(&at) || !(1.0..100.0).contains(&view) {
            return None;
        }
        // percent of what is out of view
        let hidden = high * 100.0 / view - high;
        let target = (middle - box_top - HOLD * high).clamp(-at * hidden / 100.0, (100.0 - at) * hidden / 100.0);
        if target.abs() < 1.0 {
            return None;
        }
        Some(Run { at, hidden, target, pos: 0.0, sent: 0.0, anchor: range.Clone().ok()?, anchor_top: top, last: Instant::now(), done: None, steps: 0, longest: 0 })
    }
}
