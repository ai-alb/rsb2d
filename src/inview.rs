//! Only the lines in view of another app's text are read (UI Automation `GetVisibleRanges`); at their end the app is
//! scrolled and the reading goes on. Nothing inside those lines is left out.

use std::time::Duration;

use windows::core::BSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Accessibility::{IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::{buttons, glide, pagemark, split};

/// The most text after the last sentence end that waits for the next screen, in characters.
const TAIL: usize = 300;

/// What is still to be read after the lines in view.
pub struct More {
    pattern: IUIAutomationTextPattern,
    /// From the first unread place to the end of the document.
    rest: IUIAutomationTextRange,
    /// The window of the app, for the marks.
    pub window: isize,
}

impl More {
    /// The text this is the rest of.
    pub fn pattern(&self) -> IUIAutomationTextPattern {
        self.pattern.clone()
    }

    /// The same again: the window keeps one while the next screen is taken.
    pub fn copy(&self) -> Option<More> {
        let rest = unsafe { self.rest.Clone() }.ok()?;
        Some(More { pattern: self.pattern.clone(), rest, window: self.window })
    }
}

// SAFETY: UI Automation's client objects are free-threaded, and the mark thread keeps the multithreaded apartment alive
unsafe impl Send for More {}

fn text(range: &IUIAutomationTextRange, most: i32) -> windows::core::Result<String> {
    // pictures and controls come as "object" marks: not words, so no gap by themselves
    Ok(unsafe { range.GetText(most) }?.to_string().replace('\u{fffc}', " "))
}

/// The app's lines in view, in the order of the text.
fn lines(pattern: &IUIAutomationTextPattern) -> windows::core::Result<Vec<IUIAutomationTextRange>> {
    unsafe {
        let all = pattern.GetVisibleRanges()?;
        (0..all.Length()?).map(|i| all.GetElement(i)).collect()
    }
}

/// The start of `from` up to the first words that are not in view. None: its start is not in view.
fn shown(from: &IUIAutomationTextRange, lines: &[IUIAutomationTextRange]) -> windows::core::Result<Option<IUIAutomationTextRange>> {
    unsafe {
        let shown = from.Clone()?;
        shown.MoveEndpointByRange(TextPatternRangeEndpoint_End, from, TextPatternRangeEndpoint_Start)?;
        for line in lines {
            if line.CompareEndpoints(TextPatternRangeEndpoint_End, &shown, TextPatternRangeEndpoint_End)? <= 0 {
                continue;
            }
            if line.CompareEndpoints(TextPatternRangeEndpoint_Start, &shown, TextPatternRangeEndpoint_End)? > 0 {
                let gap = shown.Clone()?;
                gap.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &shown, TextPatternRangeEndpoint_End)?;
                gap.MoveEndpointByRange(TextPatternRangeEndpoint_End, line, TextPatternRangeEndpoint_Start)?;
                let words = text(&gap, -1)?;
                let words = words.trim();
                if !words.is_empty() {
                    // a browser may leave a run inside a line (bold, code) out of its lines: a short gap that has a
                    // place on screen is in view
                    let count = words.chars().count();
                    let seen = count < TAIL && !pagemark::rects(&gap).is_empty();
                    // the size only, never the words
                    buttons::note(&format!("gap {count}, {}", if seen { "on screen" } else { "cut" }));
                    if !seen {
                        break;
                    }
                }
            }
            shown.MoveEndpointByRange(TextPatternRangeEndpoint_End, line, TextPatternRangeEndpoint_End)?;
        }
        if shown.CompareEndpoints(TextPatternRangeEndpoint_End, from, TextPatternRangeEndpoint_End)? > 0 {
            shown.MoveEndpointByRange(TextPatternRangeEndpoint_End, from, TextPatternRangeEndpoint_End)?;
        }
        Ok((!text(&shown, -1)?.trim().is_empty()).then_some(shown))
    }
}

/// `from` from the end of `part` on; None when only space is left.
fn after(from: &IUIAutomationTextRange, part: &IUIAutomationTextRange) -> windows::core::Result<Option<IUIAutomationTextRange>> {
    let rest = unsafe {
        let rest = from.Clone()?;
        rest.MoveEndpointByRange(TextPatternRangeEndpoint_Start, part, TextPatternRangeEndpoint_End)?;
        rest
    };
    let near = text(&rest, 200)?;
    // after a long run of blanks and pictures words may still come: then all that is left is asked for
    let words = !near.trim().is_empty() || near.encode_utf16().count() >= 200 && !text(&rest, -1)?.trim().is_empty();
    Ok(words.then_some(rest))
}

/// True when a sentence ends with `piece`: a full stop of `e.g.` or `Dr.` does not end one.
fn ends(piece: &str) -> bool {
    let bare = piece.trim_end().trim_end_matches(['"', '\'', ')', ']', '\u{201D}', '\u{2019}']);
    // with a word after it, the sentence rules cut there
    bare.ends_with(['.', '!', '?', '\u{2026}']) && split::sentences(&format!("{} Next", piece.trim_end())).len() > 1
}

/// The unfinished sentence at the end of `all`, when a sentence ends somewhere before it.
fn unfinished(all: &str) -> Option<&str> {
    let all = all.trim_end();
    let line = all.rsplit(['\n', '\r']).next()?;
    let pieces = split::sentences(line);
    let (last, before) = pieces.split_last()?;
    if ends(last) {
        return None;
    }
    // long sentences are also cut at commas: only a sentence end counts
    let from = before.iter().rev().find(|p| ends(p)).map_or(line.as_ptr() as usize, |p| p.as_ptr() as usize + p.len()) - all.as_ptr() as usize;
    let (head, tail) = all.split_at(from);
    head.contains(['.', '!', '?', '\u{2026}']).then(|| tail.trim_start())
}

/// Ends `part` at its last sentence end, so that a sentence cut by the edge of the screen is read whole on the next.
fn whole_sentences(part: &IUIAutomationTextRange) -> windows::core::Result<()> {
    let raw = unsafe { part.GetText(-1) }?.to_string();
    let all = raw.replace('\u{fffc}', " ");
    let Some(tail) = unfinished(&all).filter(|t| !t.is_empty() && t.chars().count() < TAIL) else { return Ok(()) };
    // a picture's mark is a space in `all` but not in the app's text: only the words before one are searched for
    let skip = all[..tail.as_ptr() as usize - all.as_ptr() as usize].chars().count();
    let start: String = raw.chars().skip(skip).take(40).take_while(|&c| c != '\u{fffc}').collect();
    unsafe {
        // from the end backwards; not found is an error
        let found = part.FindText(&BSTR::from(start.as_str()), true, false)?;
        let rest = part.Clone()?;
        rest.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &found, TextPatternRangeEndpoint_Start)?;
        // the same words may come again inside the sentence: cut only where the whole of it begins
        if text(&rest, -1)?.trim() == tail {
            part.MoveEndpointByRange(TextPatternRangeEndpoint_End, &found, TextPatternRangeEndpoint_Start)?;
        }
    }
    Ok(())
}

/// What of `from` (it ends where the document ends) is read now, and what waits. None: the app tells no lines in view,
/// or the start is not among them.
pub fn take(pattern: &IUIAutomationTextPattern, from: &IUIAutomationTextRange) -> Option<(IUIAutomationTextRange, Option<More>)> {
    let part = shown(from, &lines(pattern).ok()?).ok()??;
    // a failed look leaves the reading to end here
    if after(from, &part).ok()?.is_some() {
        let _ = whole_sentences(&part);
    }
    let more = after(from, &part).ok()?.map(|rest| More { pattern: pattern.clone(), rest, window: 0 });
    Some((part, more))
}

/// Brings the unread text to the top of its view and takes what is then in view. None: the app did not scroll to it.
pub fn scroll(more: &More, go_on: impl Fn() -> bool) -> Option<(IUIAutomationTextRange, Option<More>)> {
    // the user's own scroll comes first
    if !glide::wait_out(go_on) {
        return None;
    }
    unsafe {
        let first = more.rest.Clone().ok()?;
        first.MoveEndpointByRange(TextPatternRangeEndpoint_End, &more.rest, TextPatternRangeEndpoint_Start).ok()?;
        first.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 1).ok()?;
        // what waits is already high enough in the window (the glide brought it up): no jump
        let mut window = RECT::default();
        let high = GetWindowRect(HWND(more.window as *mut core::ffi::c_void), &mut window).is_ok()
            && pagemark::rects(&first).first().is_some_and(|line| line.1 > f64::from(window.top) && line.1 < f64::from(window.top) + 0.65 * f64::from(window.bottom - window.top));
        if !high {
            // an app that cannot scroll may still have the text in view
            let _ = first.ScrollIntoView(true);
            // the app takes a moment to have scrolled
            std::thread::sleep(Duration::from_millis(350));
        }
    }
    let (part, next) = take(&more.pattern, &more.rest)?;
    let next = next.map(|mut n| {
        n.window = more.window;
        n
    });
    Some((part, next))
}
