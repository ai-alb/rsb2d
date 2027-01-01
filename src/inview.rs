//! Only the lines in view of another app's text are read (UI Automation `GetVisibleRanges`); at their end the app is
//! scrolled and the reading goes on. Nothing inside those lines is left out.

use std::time::Duration;

use windows::core::BSTR;
use windows::Win32::UI::Accessibility::{IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character};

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
                if !text(&gap, -1)?.trim().is_empty() {
                    break;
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
    Ok((!text(&rest, 200)?.trim().is_empty()).then_some(rest))
}

/// Ends `part` at its last sentence end, so that a sentence cut by the edge of the screen is read whole on the next.
fn whole_sentences(part: &IUIAutomationTextRange) -> windows::core::Result<()> {
    unsafe {
        let mut last: Option<IUIAutomationTextRange> = None;
        for mark in [".", "!", "?"] {
            // not found is an error
            let Ok(found) = part.FindText(&BSTR::from(mark), true, false) else { continue };
            let later = match &last {
                Some(l) => found.CompareEndpoints(TextPatternRangeEndpoint_End, l, TextPatternRangeEndpoint_End)? > 0,
                None => true,
            };
            if later {
                last = Some(found);
            }
        }
        let Some(last) = last else { return Ok(()) };
        let tail = part.Clone()?;
        tail.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &last, TextPatternRangeEndpoint_End)?;
        let cut = text(&tail, -1)?;
        if !cut.trim().is_empty() && cut.chars().count() < TAIL {
            part.MoveEndpointByRange(TextPatternRangeEndpoint_End, &last, TextPatternRangeEndpoint_End)?;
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
pub fn scroll(more: &More) -> Option<(IUIAutomationTextRange, Option<More>)> {
    unsafe {
        let first = more.rest.Clone().ok()?;
        first.MoveEndpointByRange(TextPatternRangeEndpoint_End, &more.rest, TextPatternRangeEndpoint_Start).ok()?;
        first.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 1).ok()?;
        // an app that cannot scroll may still have the text in view
        let _ = first.ScrollIntoView(true);
    }
    // the app takes a moment to have scrolled
    std::thread::sleep(Duration::from_millis(350));
    let (part, next) = take(&more.pattern, &more.rest)?;
    let next = next.map(|mut n| {
        n.window = more.window;
        n
    });
    Some((part, next))
}
