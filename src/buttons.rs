//! The words of another app's text without those of its buttons. In a web page an icon button's name ("Good
//! response") is in the text UI Automation gives although no such words are on the screen. So the text is put
//! together from the page's parts one by one, and a button's parts are never entered. Nor are those of a typing
//! area (a small form with a typing box): the box and the notes around it are for writing, not for reading. Nor is
//! the time a message was sent, known by the buttons beside it.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TreeScope_Subtree, UIA_AriaRolePropertyId, UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_FrameworkIdPropertyId, UIA_IsOffscreenPropertyId,
};

use crate::db::Db;

/// The text of `range`, a part of `pattern`'s text. In a web page what buttons and typing areas say is left out; other apps, and a page
/// that cannot be walked, give the whole. `in_view`: `range` is lines on screen, so parts off screen are not asked
/// about. The calling thread has COM.
pub fn without(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange, most: i32, in_view: bool) -> windows::core::Result<String> {
    let found = by_parts(pattern, range, most, in_view);
    note(&match &found {
        Ok(Some(text)) => format!("filtered, {} bytes", text.len()),
        Ok(None) => "raw, not Chrome / Gecko".to_owned(),
        Err(e) => format!("raw, error: {e}"),
    });
    let text = match found {
        Ok(Some(text)) => text,
        _ => unsafe { range.GetText(most) }?.to_string(),
    };
    Ok(crate::skip::cut(text))
}

/// How the last readings of other apps were put together, in `walk.txt` in the data folder: to find why button names
/// are at times read. None of the text itself.
pub(crate) fn note(what: &str) {
    let file = Db::folder().join("walk.txt");
    // old notes go before the file grows large
    let old = std::fs::read_to_string(&file).ok().filter(|t| t.len() < 10_000).unwrap_or_default();
    // a note that cannot be written changes nothing for the reading
    let _ = std::fs::write(&file, format!("{old}v{} {what}\n", env!("CARGO_PKG_VERSION")));
}

/// What is asked of each element, fetched in one call for a whole part of a page.
fn asked(uia: &IUIAutomation) -> windows::core::Result<IUIAutomationCacheRequest> {
    unsafe {
        let wanted = uia.CreateCacheRequest()?;
        wanted.AddProperty(UIA_ControlTypePropertyId)?;
        wanted.AddProperty(UIA_FrameworkIdPropertyId)?;
        wanted.AddProperty(UIA_BoundingRectanglePropertyId)?;
        wanted.AddProperty(UIA_IsOffscreenPropertyId)?;
        wanted.AddProperty(UIA_AriaRolePropertyId)?;
        wanted.SetTreeScope(TreeScope_Subtree)?;
        Ok(wanted)
    }
}

/// Whether `element`, at `at`, is a typing area: a form lower than half its screen with a typing box in it. Some
/// sites put the whole page in one form, which the height tells apart.
fn typing_area(element: &IUIAutomationElement, at: &RECT) -> windows::core::Result<bool> {
    // the property may name more than one role
    if !unsafe { element.CachedAriaRole() }?.to_string().split_whitespace().any(|role| role == "form") {
        return Ok(false);
    }
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: both are ours for the call, and the size is set
    let told = unsafe { GetMonitorInfoW(MonitorFromRect(at, MONITOR_DEFAULTTONEAREST), &mut screen) }.as_bool();
    if !told || at.bottom - at.top >= (screen.rcMonitor.bottom - screen.rcMonitor.top) / 2 {
        return Ok(false);
    }
    let mut waiting = vec![element.clone()];
    while let Some(element) = waiting.pop() {
        if unsafe { element.CachedControlType() }? == UIA_EditControlTypeId {
            return Ok(true);
        }
        // no children is told as an error
        if let Ok(children) = unsafe { element.GetCachedChildren() } {
            for i in 0..unsafe { children.Length() }? {
                waiting.push(unsafe { children.GetElement(i) }?);
            }
        }
    }
    Ok(false)
}

/// Whether `element` lies inside a typing area: a click in the empty box gives a range that does not reach out of
/// the form, so the walk below would never meet the form itself.
fn within_typing_area(uia: &IUIAutomation, wanted: &IUIAutomationCacheRequest, element: &IUIAutomationElement) -> windows::core::Result<bool> {
    let walker = unsafe { uia.ControlViewWalker() }?;
    let mut element = element.clone();
    for _ in 0..64 {
        // the top has no parent, told as an error
        let Ok(parent) = (unsafe { walker.GetParentElement(&element) }) else { break };
        element = parent;
        if unsafe { element.CurrentControlType() }? == UIA_DocumentControlTypeId {
            break;
        }
        // asked first, so that only a form's parts are fetched
        if unsafe { element.CurrentAriaRole() }?.to_string().split_whitespace().any(|role| role == "form") {
            let form = unsafe { element.BuildUpdatedCache(wanted) }?;
            if typing_area(&form, &unsafe { form.CachedBoundingRectangle() }?)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Whether `words` are a clock time and nothing else: `8:08`, `14:30`, `8:08 AM`, `8:08 p.m.`.
fn is_time(words: &str) -> bool {
    let short: String = words.chars().filter(|&c| !c.is_whitespace() && c != '.').flat_map(char::to_lowercase).collect();
    let clock = short.strip_suffix("am").or_else(|| short.strip_suffix("pm")).unwrap_or(&short);
    let Some((hour, minute)) = clock.split_once(':') else { return false };
    let number = |s: &str| (!s.is_empty() && s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u32>().ok()).flatten();
    minute.len() == 2 && number(hour).is_some_and(|h| h < 24) && number(minute).is_some_and(|m| m < 60)
}

/// Where the buttons of the page under `root` are.
fn buttons(root: &IUIAutomationElement) -> windows::core::Result<Vec<RECT>> {
    let mut found = Vec::new();
    let mut waiting = vec![root.clone()];
    while let Some(element) = waiting.pop() {
        if unsafe { element.CachedControlType() }? == UIA_ButtonControlTypeId {
            found.push(unsafe { element.CachedBoundingRectangle() }?);
            continue;
        }
        // no children is told as an error
        if let Ok(children) = unsafe { element.GetCachedChildren() } {
            for i in 0..unsafe { children.Length() }? {
                waiting.push(unsafe { children.GetElement(i) }?);
            }
        }
    }
    Ok(found)
}

/// Whether a small button stands in the row of the text at `at`, near it: a message's row of time and actions. A time
/// in a table or a list has none.
fn beside_button(at: &RECT, buttons: &[RECT]) -> bool {
    let high = at.bottom - at.top;
    high > 0
        && buttons.iter().any(|b| {
            let middle = (b.top + b.bottom) / 2;
            let apart = (b.left - at.right).max(at.left - b.right);
            b.right > b.left && b.bottom > b.top && b.bottom - b.top <= 4 * high && middle >= at.top - high / 2 && middle <= at.bottom + high / 2 && apart <= 15 * high
        })
}

/// None: not a web page.
fn by_parts(pattern: &IUIAutomationTextPattern, range: &IUIAutomationTextRange, most: i32, in_view: bool) -> windows::core::Result<Option<String>> {
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }?;
    let wanted = asked(&uia)?;
    // the page under `range`
    let root = unsafe { range.GetEnclosingElement()?.BuildUpdatedCache(&wanted) }?;
    let framework = unsafe { root.CachedFrameworkId() }?.to_string();
    if framework != "Chrome" && framework != "Gecko" {
        return Ok(None);
    }
    if within_typing_area(&uia, &wanted, &root)? {
        return Ok(Some(String::new()));
    }
    let most = usize::try_from(most).unwrap_or(usize::MAX);
    let mut text = String::new();
    // the part taken last
    let mut last: Option<IUIAutomationTextRange> = None;
    let buttons = buttons(&root)?;
    // the elements still to be looked at, the next one on top
    let mut waiting = vec![root];
    while let Some(element) = waiting.pop() {
        if unsafe { element.CachedControlType() }? == UIA_ButtonControlTypeId {
            continue;
        }
        // text kept for screen readers only sits in a box of a pixel or so
        let at = unsafe { element.CachedBoundingRectangle() }?;
        if (1..=2).contains(&(at.right - at.left)) && (1..=2).contains(&(at.bottom - at.top)) {
            continue;
        }
        if typing_area(&element, &at)? {
            continue;
        }
        // no children is told as an error
        if let Ok(children) = unsafe { element.GetCachedChildren() } {
            let count = unsafe { children.Length() }?;
            if count > 0 {
                for i in (0..count).rev() {
                    waiting.push(unsafe { children.GetElement(i) }?);
                }
                continue;
            }
        }
        // asking about each part takes time: on a long page most are out of sight
        if in_view && unsafe { element.CachedIsOffscreen() }?.as_bool() {
            continue;
        }
        // one that is not in the text has no range
        let Ok(part) = (unsafe { pattern.RangeFromChild(&element) }) else { continue };
        unsafe {
            if part.CompareEndpoints(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_Start)? <= 0 {
                continue;
            }
            // the parts come in the order of the text: nothing after this one is wanted
            if part.CompareEndpoints(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_End)? >= 0 {
                break;
            }
            if part.CompareEndpoints(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_Start)? < 0 {
                part.MoveEndpointByRange(TextPatternRangeEndpoint_Start, range, TextPatternRangeEndpoint_Start)?;
            }
            if part.CompareEndpoints(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_End)? > 0 {
                part.MoveEndpointByRange(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_End)?;
            }
        }
        let words = unsafe { part.GetText(-1) }?.to_string();
        // a picture or an empty box would only add blank lines
        if words.chars().all(|c| c.is_whitespace() || c == '\u{fffc}') {
            continue;
        }
        if is_time(&words) && beside_button(&at, &buttons) {
            continue;
        }
        if let Some(last) = &last {
            // what lies between two parts gives only its line end or space, never its words
            let between = unsafe {
                let gap = last.Clone()?;
                gap.MoveEndpointByRange(TextPatternRangeEndpoint_Start, last, TextPatternRangeEndpoint_End)?;
                gap.MoveEndpointByRange(TextPatternRangeEndpoint_End, &part, TextPatternRangeEndpoint_Start)?;
                gap.GetText(-1)?.to_string()
            };
            if between.contains(['\n', '\r']) {
                text.push('\n');
            } else if !between.is_empty() {
                text.push(' ');
            }
        }
        text.push_str(&words);
        last = Some(part);
        if text.len() >= most {
            break;
        }
    }
    Ok(Some(text))
}
