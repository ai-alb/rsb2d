//! The words of another app's text without those of its buttons. An icon button's name ("Good response") is in the
//! text UI Automation gives although no such words are on the screen.

use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TreeScope_Subtree, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
};

/// The text of `range`, a part of `pattern`'s text, with what buttons in it say left out. An app that cannot tell its
/// buttons gives the whole. The calling thread has COM.
pub fn without(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange, most: i32) -> windows::core::Result<String> {
    let cuts = buttons(pattern, range).unwrap_or_default();
    let mut text = String::new();
    unsafe {
        let left = range.Clone()?;
        // what of the last button's name is still in the text after it
        let mut name = String::new();
        for (cut, called) in &cuts {
            if cut.CompareEndpoints(TextPatternRangeEndpoint_End, &left, TextPatternRangeEndpoint_Start)? < 0 {
                continue;
            }
            if cut.CompareEndpoints(TextPatternRangeEndpoint_Start, &left, TextPatternRangeEndpoint_Start)? > 0 {
                let before = left.Clone()?;
                before.MoveEndpointByRange(TextPatternRangeEndpoint_End, cut, TextPatternRangeEndpoint_Start)?;
                text.push_str(after_name(&before.GetText(most)?.to_string(), &name));
                text.push(' ');
            }
            // a range over the whole name leaves nothing of it behind
            name = if cut.GetText(-1)?.to_string().trim() == called.trim() { String::new() } else { called.clone() };
            left.MoveEndpointByRange(TextPatternRangeEndpoint_Start, cut, TextPatternRangeEndpoint_End)?;
        }
        text.push_str(after_name(&left.GetText(most)?.to_string(), &name));
    }
    Ok(text)
}

/// A browser can give an icon button a range of one letter or none, though the text there is its whole name: `chunk`,
/// the text after that range, without the rest of `name` at its start.
fn after_name<'a>(chunk: &'a str, name: &str) -> &'a str {
    let bare = chunk.trim_start();
    // none or one letter of the name was in the range
    for taken in 0..=1 {
        let mut tail = name.chars();
        tail.by_ref().take(taken).for_each(drop);
        let tail = tail.as_str();
        if tail.chars().count() < 2 {
            continue;
        }
        if let Some(after) = bare.strip_prefix(tail).filter(|a| !a.starts_with(char::is_alphanumeric)) {
            return after;
        }
    }
    chunk
}

/// Where the buttons inside `range` are, and what each is called, in the order of the page.
fn buttons(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange) -> windows::core::Result<Vec<(IUIAutomationTextRange, String)>> {
    let mut found = Vec::new();
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let button = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ButtonControlTypeId.0))?;
        let all = range.GetEnclosingElement()?.FindAll(TreeScope_Subtree, &button)?;
        for i in 0..all.Length()? {
            // one that is not in the text has no range
            let element = all.GetElement(i)?;
            let Ok(at) = pattern.RangeFromChild(&element) else { continue };
            // one with an empty range may stand at the very start
            if at.CompareEndpoints(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_Start)? >= 0 && at.CompareEndpoints(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_End)? < 0 {
                let name = element.CurrentName().map(|n| n.to_string()).unwrap_or_default();
                found.push((at, name));
            }
        }
    }
    Ok(found)
}
