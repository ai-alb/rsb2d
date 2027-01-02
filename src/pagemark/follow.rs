//! How the mark thread follows the reading: the page is glided to it, a scroll by the user comes first, and the marks
//! ride along with a glide.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use super::{rects, Mark, Read, Spot, LOOK};
use crate::glide;

/// Between the steps of a glide: under the 16 ms tick of Windows, so each tick is one step.
const GLIDE: Duration = Duration::from_millis(10);
/// Between looks while the user scrolls, so that the marks keep up with the page.
const HELD: Duration = Duration::from_millis(40);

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
}

impl Carried {
    pub fn new() -> Carried {
        Carried { base: Vec::new(), looked: Instant::now(), moved: 0 }
    }

    /// One turn of the mark thread: the marks to show now. `told`: an order came in.
    pub fn step(&mut self, read: &mut Option<Read>, spot: Option<Spot>, told: bool) -> Vec<Mark> {
        if glide::held() {
            if let Some(read) = read.as_mut() {
                read.user_took_over(spot);
            }
        }
        let busy = read.as_mut().is_some_and(|r| r.glide.tick());
        // while gliding the marks are moved along, and looked up only now and then: a look takes long
        if told || !busy || self.looked.elapsed() >= LOOK {
            self.base = match (read.as_mut(), spot) {
                (Some(read), Some(spot)) => read.marks(spot),
                _ => Vec::new(),
            };
            let off = read.as_ref().map_or(0, |r| r.glide.correction());
            self.base.iter_mut().for_each(|m| m.at.top += off);
            self.moved = read.as_ref().map_or(0, |r| r.glide.moved());
            self.looked = Instant::now();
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
}

impl Read {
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
