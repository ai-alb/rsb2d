//! Follows the reading on another app's page (user): the line being said is held at the middle of the scrolling box or
//! just below it, moved up in small steps, before it can go under what a page lays over its bottom (a typing box).

use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationScrollPattern, IUIAutomationTextRange, UIA_ScrollPatternId};

use crate::buttons::note;

/// Where the middle of the line is held, as a share of the box's height from its top.
const HOLD: f64 = 0.52;
/// A line below this share starts a glide.
const START: f64 = 0.60;
/// The share of what is left that one step moves, and the least it moves, in pixels.
const EASE: f64 = 0.18;
const LEAST: f64 = 3.0;
/// `SetScrollPercent`: this direction is left as it is (`UIA_ScrollPatternNoScroll`).
const LEFT_AS_IS: f64 = -1.0;

type Scroller = (IUIAutomationScrollPattern, IUIAutomationElement);

#[derive(Default)]
pub struct Glide {
    /// Looked for once: None inside = the app has none.
    scroller: Option<Option<Scroller>>,
    moving: bool,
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
    /// One step towards holding the line with its middle at `middle` (screen pixels). `least`: the smallest height of a
    /// box worth scrolling. True = more steps are to come.
    pub fn step(&mut self, range: &IUIAutomationTextRange, middle: f64, least: i32) -> bool {
        let found = self.scroller.get_or_insert_with(|| {
            let found = scroller(range, least);
            if found.is_none() {
                note("glide: no scrolling box");
            }
            found
        });
        let Some((pattern, element)) = found else { return false };
        self.moving = move_up(pattern, element, middle, self.moving).unwrap_or(false);
        self.moving
    }
}

fn move_up(pattern: &IUIAutomationScrollPattern, element: &IUIAutomationElement, middle: f64, moving: bool) -> Option<bool> {
    unsafe {
        let r = element.CurrentBoundingRectangle().ok()?;
        let (top, high) = (f64::from(r.top), f64::from(r.bottom - r.top));
        let share = (middle - top) / high;
        // out of the box: the user has scrolled elsewhere and is left alone
        if !(0.0..=1.0).contains(&share) || share <= if moving { HOLD } else { START } {
            return Some(false);
        }
        let (at, view) = (pattern.CurrentVerticalScrollPercent().ok()?, pattern.CurrentVerticalViewSize().ok()?);
        if !(0.0..100.0).contains(&at) || !(1.0..100.0).contains(&view) {
            return Some(false);
        }
        let left = middle - top - HOLD * high;
        let step = (left * EASE).max(LEAST).min(left);
        // percent of what is out of view
        let hidden = high * 100.0 / view - high;
        pattern.SetScrollPercent(LEFT_AS_IS, (at + step * 100.0 / hidden).min(100.0)).ok()?;
        Some(left > LEAST)
    }
}
