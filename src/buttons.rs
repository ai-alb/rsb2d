//! The words of another app's text without those of its buttons. An icon button's name ("Good response") is in the
//! text UI Automation gives although no such words are on the screen.

use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character, TreeScope_Subtree, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
};

/// The text of `range`, a part of `pattern`'s text, with what buttons in it say left out. An app that cannot tell its
/// buttons gives the whole. The calling thread has COM.
pub fn without(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange, most: i32) -> windows::core::Result<String> {
    let cuts = buttons(pattern, range).unwrap_or_default();
    let mut text = String::new();
    unsafe {
        let left = range.Clone()?;
        for cut in &cuts {
            if cut.CompareEndpoints(TextPatternRangeEndpoint_End, &left, TextPatternRangeEndpoint_Start)? <= 0 {
                continue;
            }
            if cut.CompareEndpoints(TextPatternRangeEndpoint_Start, &left, TextPatternRangeEndpoint_Start)? > 0 {
                let before = left.Clone()?;
                before.MoveEndpointByRange(TextPatternRangeEndpoint_End, cut, TextPatternRangeEndpoint_Start)?;
                text.push_str(&before.GetText(most)?.to_string());
                text.push(' ');
            }
            left.MoveEndpointByRange(TextPatternRangeEndpoint_Start, cut, TextPatternRangeEndpoint_End)?;
        }
        text.push_str(&left.GetText(most)?.to_string());
    }
    Ok(text)
}

/// Where the buttons inside `range` are, in the order of the page.
fn buttons(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange) -> windows::core::Result<Vec<IUIAutomationTextRange>> {
    let mut found = Vec::new();
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let button = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ButtonControlTypeId.0))?;
        let all = range.GetEnclosingElement()?.FindAll(TreeScope_Subtree, &button)?;
        for i in 0..all.Length()? {
            // one that is not in the text has no range
            let element = all.GetElement(i)?;
            let Ok(at) = pattern.RangeFromChild(&element) else { continue };
            let at = named(&at, &element).unwrap_or(at);
            if at.CompareEndpoints(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_Start)? > 0 && at.CompareEndpoints(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_End)? < 0 {
                found.push(at);
            }
        }
    }
    Ok(found)
}

/// A browser can give an icon button a range of one letter or none, though the text there is its whole name: the range
/// from the same start over that name. None: the text there is not the name, or `at` already covers it.
fn named(at: &IUIAutomationTextRange, element: &IUIAutomationElement) -> Option<IUIAutomationTextRange> {
    unsafe {
        let name = element.CurrentName().ok()?.to_string();
        if name.is_empty() {
            return None;
        }
        let whole = at.Clone().ok()?;
        whole.MoveEndpointByRange(TextPatternRangeEndpoint_End, at, TextPatternRangeEndpoint_Start).ok()?;
        whole.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, i32::try_from(name.chars().count()).ok()?).ok()?;
        let longer = whole.CompareEndpoints(TextPatternRangeEndpoint_End, at, TextPatternRangeEndpoint_End).ok()? > 0;
        (longer && whole.GetText(-1).ok()?.to_string() == name).then_some(whole)
    }
}
