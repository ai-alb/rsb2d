//! More British reading (user): signs (`=`, `×`, `~5`, `#5`, `1920x1080`), Roman numerals (`World War II`, `Henry VIII`), a
//! score (`a 2-0 win`) and a number to ring (`call 999`). Part of the text swap of `british.rs`.

use crate::british::{is_digits, Part};
use crate::numbers::{cardinal, ordinal};

/// Word `i` and the one before it are in the same phrase.
fn joined(words: &[Part], i: usize) -> bool {
    i > 0 && i < words.len() && words[i - 1].tail.trim().is_empty() && words[i].lead.is_empty()
}

/// The word before `i` in the same phrase.
fn before<'a>(words: &[Part<'a>], i: usize) -> Option<&'a str> {
    joined(words, i).then(|| words[i - 1].core)
}

/// The word after `i` in the same phrase.
fn after<'a>(words: &[Part<'a>], i: usize) -> Option<&'a str> {
    joined(words, i + 1).then(|| words[i + 1].core)
}

/// A sign that is said wherever it stands alone, or before a number.
fn sign(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{2260}' => "not equal to",
        '\u{2264}' => "less than or equal to",
        '\u{2265}' => "greater than or equal to",
        '\u{2248}' => "approximately",
        '\u{2192}' => "to",
        '\u{d7}' => "times",
        '\u{f7}' => "divided by",
        '\u{b1}' => "plus or minus",
        _ => return None,
    })
}

/// `1920x1080` is "1920 by 1080". Not `0x10`, a code.
fn size(s: &str) -> Option<String> {
    let parts: Vec<&str> = s.split(['x', '\u{d7}']).collect();
    (parts.len() > 1 && parts[0] != "0" && parts.iter().all(|p| is_digits(p))).then(|| parts.join(" by "))
}

fn symbol(words: &[Part], i: usize) -> Option<String> {
    let core = words[i].core;
    let mut chars = core.chars();
    let first = chars.next()?;
    let rest = chars.as_str();
    let number = rest.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '$' | '\u{a3}' | '\u{20ac}'));
    if rest.is_empty() {
        let between = i > 0 && i + 1 < words.len();
        return match first {
            '=' if between => Some("equals".to_owned()),
            'x' if before(words, i).is_some_and(is_digits) && after(words, i).is_some_and(is_digits) => Some("by".to_owned()),
            c => sign(c).map(str::to_owned),
        };
    }
    let said = match first {
        '~' => "about",
        '#' => "number",
        '<' => "less than",
        '>' => "more than",
        '\u{2212}' => "minus",
        c => match sign(c) {
            Some(s) => s,
            None => return size(core),
        },
    };
    number.then(|| format!("{said} {rest}"))
}

/// `a 2-1 win` is "two one", `won 2-0` is "two nil". Only where the words round it tell a score: `2-1` else stays a range.
fn score(words: &[Part], i: usize) -> Option<String> {
    let (a, b) = words[i].core.split_once(['-', '\u{2013}'])?;
    if !is_digits(a) || !is_digits(b) || a.len() > 2 || b.len() > 2 {
        return None;
    }
    let noun = after(words, i).is_some_and(|w| ["win", "victory", "defeat", "draw", "loss", "lead"].contains(&w));
    let verb = before(words, i).is_some_and(|w| ["won", "beat", "drew", "lost"].contains(&w))
        && after(words, i).is_none_or(|w| ["against", "to", "at", "over", "away", "on", "thanks", "after"].contains(&w));
    let said = |n: &str| if n == "0" { "nil".to_owned() } else { cardinal(n).join(" ") };
    (noun || verb).then(|| format!("{} {}", said(a), said(b)))
}

/// `call 999` is "call nine nine nine".
fn ring(words: &[Part], i: usize) -> Option<String> {
    let core = words[i].core;
    let verb = before(words, i)?.to_lowercase();
    let verbs = ["call", "calls", "called", "calling", "dial", "dialled", "dialling", "ring", "rang", "phone", "phoned"];
    if !verbs.contains(&verb.as_str()) || !["999", "111", "112", "101"].contains(&core) || after(words, i) == Some("times") {
        return None;
    }
    Some(core.chars().flat_map(|c| cardinal(&c.to_string())).collect::<Vec<_>>().join(" "))
}

/// The value of a Roman numeral of `I`, `V`, `X` written the usual way (1 to 39).
fn roman(s: &str) -> Option<usize> {
    const ONES: [&str; 10] = ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];
    let units = s.trim_start_matches('X');
    let tens = s.len() - units.len();
    let n = tens * 10 + ONES.iter().position(|o| *o == units)?;
    (tens <= 3 && n > 0).then_some(n)
}

/// Words a Roman numeral counts: `Chapter IV` is "Chapter four".
const HEADS: [&str; 13] =
    ["War", "Chapter", "Part", "Section", "Volume", "Book", "Act", "Scene", "Appendix", "Phase", "Stage", "Type", "Grade"];
/// Names of rulers and popes: `Henry VIII` is "Henry the eighth".
const NAMES: [&str; 22] = [
    "Henry", "George", "Edward", "Elizabeth", "Charles", "James", "William", "Louis", "Richard", "Mary", "John", "Paul", "Pius",
    "Benedict", "Leo", "Gregory", "Philip", "Peter", "Nicholas", "Alexander", "Catherine", "Frederick",
];

fn numeral(words: &[Part], i: usize) -> Option<String> {
    let core = words[i].core;
    let (number, owns) = match core.find(['\'', '\u{2019}']) {
        Some(at) => core.split_at(at),
        None => (core, ""),
    };
    let n = roman(number)?;
    let head = before(words, i)?;
    // `I` is most often the word: only after `War`, before a mark or `of`, or at the end.
    let alone = number == "I" && head != "War";
    if alone && words[i].tail.trim().is_empty() && i + 1 < words.len() && words[i + 1].core != "of" {
        return None;
    }
    let digits = n.to_string();
    if HEADS.contains(&head) {
        Some(format!("{}{owns}", cardinal(&digits).join(" ")))
    } else if NAMES.contains(&head) {
        Some(format!("the {}{owns}", ordinal(cardinal(&digits)).join(" ")))
    } else {
        None
    }
}

/// Puts what each of these is said as into `said`.
pub fn fix(words: &[Part], said: &mut [String]) {
    for (i, s) in said.iter_mut().enumerate() {
        if let Some(new) = symbol(words, i).or_else(|| score(words, i)).or_else(|| ring(words, i)).or_else(|| numeral(words, i)) {
            *s = new;
        }
    }
}
