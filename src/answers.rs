//! A chat page marks the text of its answers and of the user's messages with class names. Where a page has such parts,
//! only they are read: the typing box, buttons, times and notes around them never come into it. A page without them is read as before.

use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TreeScope_Subtree, UIA_ClassNamePropertyId, UIA_DocumentControlTypeId,
};

use crate::buttons::{by_parts, note};

/// The classes of an answer's text and of a message of the user's on that page.
const MARKS: [&str; 2] = ["standard-markdown", "cds-user-message-body"];

/// The marked parts of the page that holds `element`, in the order of the page. One call fetches the whole page.
/// `looked`: counts the parts gone through and those of them with a class name, for `walk.txt`.
fn answers(uia: &IUIAutomation, element: &IUIAutomationElement, looked: &mut (usize, usize)) -> windows::core::Result<Vec<IUIAutomationElement>> {
    let walker = unsafe { uia.ControlViewWalker() }?;
    let mut page = element.clone();
    for _ in 0..64 {
        if unsafe { page.CurrentControlType() }? == UIA_DocumentControlTypeId {
            break;
        }
        // the top has no parent, told as an error
        let Ok(parent) = (unsafe { walker.GetParentElement(&page) }) else { break };
        page = parent;
    }
    let page = unsafe {
        let wanted = uia.CreateCacheRequest()?;
        wanted.AddProperty(UIA_ClassNamePropertyId)?;
        wanted.SetTreeScope(TreeScope_Subtree)?;
        // a plain box with a class name is left out of the other views
        wanted.SetTreeFilter(&uia.RawViewCondition()?)?;
        page.BuildUpdatedCache(&wanted)?
    };
    let mut found = Vec::new();
    // the next one on top
    let mut waiting = vec![page];
    while let Some(element) = waiting.pop() {
        let classes = unsafe { element.CachedClassName() }?.to_string();
        looked.0 += 1;
        looked.1 += usize::from(!classes.is_empty());
        if classes.split_whitespace().any(|class| MARKS.contains(&class)) {
            found.push(element);
            continue;
        }
        // no children is told as an error
        if let Ok(children) = unsafe { element.GetCachedChildren() } {
            for i in (0..unsafe { children.Length() }?).rev() {
                waiting.push(unsafe { children.GetElement(i) }?);
            }
        }
    }
    Ok(found)
}

/// `answer`'s text cut to `range`. None: it has no range, or none of it is in `range`.
fn within(range: &IUIAutomationTextRange, answer: &IUIAutomationTextRange) -> windows::core::Result<Option<IUIAutomationTextRange>> {
    unsafe {
        if answer.CompareEndpoints(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_Start)? <= 0 || answer.CompareEndpoints(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_End)? >= 0 {
            return Ok(None);
        }
        let part = answer.Clone()?;
        if part.CompareEndpoints(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_Start)? < 0 {
            part.MoveEndpointByRange(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_Start)?;
        }
        if part.CompareEndpoints(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_End)? > 0 {
            part.MoveEndpointByRange(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_End)?;
        }
        Ok(Some(part))
    }
}

/// As `by_parts`, kept to the marked parts when the page has them.
pub fn read(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange, most: i32, in_view: bool) -> windows::core::Result<Option<String>> {
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }?;
    let element = unsafe { range.GetEnclosingElement() }?;
    let framework = unsafe { element.CurrentFrameworkId() }?.to_string();
    if framework != "Chrome" && framework != "Gecko" {
        return Ok(None);
    }
    let started = std::time::Instant::now();
    // a page that cannot be searched is read as before
    let mut looked = (0, 0);
    let found = answers(&uia, &element, &mut looked).unwrap_or_else(|e| {
        note(&format!("answers error: {e}"));
        Vec::new()
    });
    let took = started.elapsed().as_millis();
    // one that is not in the text has no range
    let ranges: Vec<IUIAutomationTextRange> = found.iter().filter_map(|answer| unsafe { pattern.RangeFromChild(answer) }.ok()).collect();
    note(&format!("answers {}, in text {}, page {took} ms, {} parts, {} with a class", found.len(), ranges.len(), looked.0, looked.1));
    if ranges.is_empty() {
        return by_parts(pattern, range, most, in_view);
    }
    let mut text = String::new();
    for answer in &ranges {
        let Some(part) = within(range, answer)? else { continue };
        let words = by_parts(pattern, &part, most, in_view)?.unwrap_or_default();
        if words.trim().is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&words);
        if text.len() >= usize::try_from(most).unwrap_or(usize::MAX) {
            break;
        }
    }
    Ok(Some(text))
}
