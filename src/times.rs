//! A message's time, shown only under the pointer (`10:33 AM` beside `Copy`, `Retry`): apps are not told that it is
//! unseen, so a line that is only a clock time, next to left-out buttons, is left out with them.

/// `10:33`, `9:05 pm`.
fn is_time(line: &str) -> bool {
    let line = line.trim().to_ascii_lowercase();
    let clock = line.strip_suffix("am").or_else(|| line.strip_suffix("pm")).unwrap_or(&line).trim_end();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    clock.split_once(':').is_some_and(|(h, m)| h.len() <= 2 && m.len() == 2 && digits(h) && digits(m))
}

/// Takes such lines out of `text`. `left_out`: words already left out, each at the start of a line, in order; the
/// times join them, so that the words can all be put back for the search on the page.
pub fn leave_out(text: &str, left_out: Vec<(usize, String)>) -> (String, Vec<(usize, String)>) {
    let mut lines = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        lines.push((at, line));
        at += line.len();
    }
    let said: Vec<usize> = (0..lines.len()).filter(|&i| !lines[i].1.trim().is_empty()).collect();
    let mut gone = vec![false; lines.len()];
    for (place, _) in &left_out {
        // the nearest line with words after the buttons, and before them
        let next = said.partition_point(|&i| lines[i].0 < *place);
        for &i in said[next.saturating_sub(1)..].iter().take(if next == 0 { 1 } else { 2 }) {
            gone[i] = is_time(lines[i].1);
        }
    }
    let (mut out, mut all) = (String::new(), Vec::new());
    let mut words = left_out.into_iter().peekable();
    for (i, (at, line)) in lines.into_iter().enumerate() {
        while let Some((_, w)) = words.next_if(|w| w.0 <= at) {
            all.push((out.len(), w));
        }
        if gone[i] {
            all.push((out.len(), line.to_owned()));
        } else {
            out.push_str(line);
        }
    }
    all.extend(words.map(|(_, w)| (out.len(), w)));
    (out, all)
}
