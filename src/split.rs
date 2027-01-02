//! Where a text is cut into sentences, and the silence after each (`chunks.rs` makes their sound).

use std::time::Duration;

use crate::chunks::{LEAD, TAIL};

/// Cuts a block at sentence ends; a long sentence also at a comma, a dash or a place for a breath. Every part is kept.
pub fn cut(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut end_mark) = (0, false);
    for (i, ch) in text.char_indices() {
        let long = i - start;
        if ch.is_whitespace() {
            if (end_mark && !(marker(&text[start..i]) && opens_line(&text[..i])) && !abbreviation(&text[..i], &text[i..])) || (long > 150 && text[..i].ends_with([',', ';', ':', '\u{2014}', '\u{2013}'])) {
                out.push(&text[start..i]);
                start = i;
            } else if long > 250 {
                // No mark to cut at: a place for a breath, not just the first space (`breaks.rs`).
                let at = crate::breaks::best_cut(text, start, i);
                out.push(&text[start..at]);
                start = at;
            }
        }
        // A closing quote or bracket keeps the sentence end before it.
        end_mark = matches!(ch, '.' | '!' | '?' | '\u{2026}') || (end_mark && matches!(ch, '"' | '\'' | ')' | '\u{201D}' | '\u{2019}'));
    }
    out.push(&text[start..]);
    out
}

/// A list number that opens its line (`1.`, `12.`): it is said with what follows, not as a sentence of its own.
pub(crate) fn marker(part: &str) -> bool {
    part.trim().strip_suffix('.').is_some_and(|n| (1..=2).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The number at the end of `before` has nothing but space ahead of it on its line.
fn opens_line(before: &str) -> bool {
    let ahead = before.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    ahead.trim().is_empty() || ahead.trim_end_matches([' ', '\t']).ends_with('\n')
}

/// Titles and the like that end in a full stop inside a sentence (`Mr.`, `Dr.`).
const TITLES: [&str; 17] = ["mr", "mrs", "ms", "dr", "prof", "st", "mt", "jr", "sr", "gen", "col", "capt", "lt", "sgt", "rev", "hon", "vs"];

/// Capital words that open a sentence far more often than they follow an abbreviation inside one: after an abbreviation they are a
/// sentence start (Punkt, Kiss and Strunk 2006, "abbreviation + frequent sentence starter"; `research.md` N28). Own list, lower case.
const STARTERS: &[&str] = &[
    "the", "a", "an", "he", "she", "it", "they", "we", "i", "you", "this", "that", "these", "those", "there", "here", "his", "her", "their", "our",
    "my", "its", "your", "in", "on", "at", "by", "for", "from", "with", "without", "but", "and", "or", "so", "yet", "if", "when", "while", "as",
    "after", "before", "then", "now", "one", "some", "many", "most", "all", "no", "not", "what", "who", "why", "how", "where", "which", "once",
    "because", "although", "though", "however", "perhaps", "maybe", "today", "yesterday", "later", "yes", "will", "would", "can", "could",
];

/// Words that name a kind of thing and take a capital letter as its name: `Room B.`, `Plan B.`, `Vitamin C.`. A lone capital after one
/// of them is a label, not an initial, so its full stop can end the sentence (`Room B. Tom came in.`).
const LABELS: &[&str] = &[
    "room", "plan", "option", "chapter", "part", "section", "type", "vitamin", "hepatitis", "grade", "class", "group", "team", "exhibit", "appendix",
    "level", "phase", "step", "act", "scene", "unit", "gate", "ward", "zone", "block", "wing", "building", "platform", "figure", "table", "item",
    "case", "category", "tier", "annex", "stage", "route",
];

/// The text before a white space ends in an abbreviation, so the full stop is not a sentence end: a title (`Mr.`), or letters with
/// full stops (`U.S.`, `e.g.`) when the next word starts in lower case (`the U.S. and the U.K. agreed`). Before a capital: initials in a
/// row (`J. R. R. Tolkien`), and an initial or letters with full stops before a capital word that does not open sentences (`J. Smith`,
/// `the U.S. Army`); not before `The`, `He`, ... (`in the U.S. The`), and not `I.`. A full stop wrongly kept costs less than one cut in
/// the middle of a name: the model still says the stop it sees.
pub fn abbreviation(before: &str, after: &str) -> bool {
    let from = before.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(k, c)| k + c.len_utf8());
    let word = before[from..].trim_start_matches(['"', '\'', '(', '[', '\u{201C}', '\u{2018}']).trim_end_matches(['"', '\'', ')', ']', '\u{201D}', '\u{2019}']);
    let Some(body) = word.strip_suffix('.') else { return false };
    if TITLES.contains(&body.to_lowercase().as_str()) || crate::abbr::keeps(body, after.trim_start().chars().next()) {
        return true;
    }
    let parts: Vec<&str> = body.split('.').collect();
    if !parts.iter().all(|p| p.chars().count() == 1 && p.chars().all(char::is_alphabetic)) {
        return false;
    }
    let token = after.split_whitespace().next().unwrap_or("").trim_start_matches(['"', '\'', '(', '[', '\u{201C}', '\u{2018}']);
    let Some(next) = token.chars().next() else { return false };
    if next.is_lowercase() {
        return parts.len() >= 2;
    }
    // A capital follows: `U.S.`, `e.g.` (letters with full stops), or one capital letter alone that is not `I`.
    let initial = parts.len() == 1 && body.chars().all(char::is_uppercase) && body != "I";
    // `Room B. Tom`: after a word of `LABELS` the capital is a name of a thing, not an initial.
    if initial && before[..from].split_whitespace().next_back().is_some_and(|w| LABELS.contains(&w.trim_matches(|c: char| !c.is_alphabetic()).to_lowercase().as_str())) {
        return false;
    }
    if !next.is_uppercase() || !(parts.len() >= 2 || initial) {
        return false;
    }
    let word: String = token.chars().take_while(|c| c.is_alphabetic()).collect();
    // Another initial: `J. R. R.`.
    if word.chars().count() == 1 && token[word.len()..].starts_with('.') {
        return true;
    }
    !STARTERS.contains(&word.to_lowercase().as_str())
}

/// The sentences of a block: `cut` without the parts that have no letter or digit, except a part of only full stops (`......`).
pub fn sentences(text: &str) -> Vec<&str> {
    let mut out = cut(text);
    out.retain(|s| s.chars().any(char::is_alphanumeric) || dots(s));
    out
}

/// A part of only full stops: two or more, or `…`.
pub(crate) fn dots(text: &str) -> bool {
    let t = text.trim();
    t.chars().all(|c| c == '.' || c == '\u{2026}') && (t.chars().count() >= 2 || t.contains('\u{2026}'))
}

/// The silence after a call, by how its text ends. Placeholder values until the user has listened.
pub fn pause(text: &str, paragraph_end: bool, speed: f32) -> Duration {
    let mark = text.trim_end().trim_end_matches(['"', '\'', ')', ']', '\u{201D}', '\u{2019}']).chars().last();
    // A short sentence (`Yes.`) is followed by less silence, a long one by more (`research.md` N27: the model's own
    // silence after a sentence grows with its length, 540 ms after one word, 750 ms after 30 words).
    let words = text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count();
    let whole: usize = match mark {
        Some('!') if !paragraph_end => 450,
        Some('.' | '?' | '\u{2026}') if !paragraph_end => match words {
            1..=4 => 380,
            25.. => 620,
            _ => 520,
        },
        _ if paragraph_end => 800,
        // A comma or a dash, or a long sentence cut in the middle (`cut`): the breath of a comma.
        _ => 330,
    };
    // The sound has silence at both ends already; only what is added to it follows the speed.
    Duration::from_secs_f32(whole.saturating_sub(LEAD + TAIL) as f32 / 1000.0 * gap_scale(speed))
}

/// How the silence added between clauses and sentences follows the speed: the model's own silences are 680 ms at the end of a
/// sentence at speed 0.8, 540 at 1.0 and 440 at 1.25 (`research.md` N27), so 1 / speed, within 0.6 - 1.6.
pub(crate) fn gap_scale(speed: f32) -> f32 {
    (1.0 / speed.max(0.1)).clamp(0.6, 1.6)
}
