//! British reading of what the html has no rule for, as the words a British reader says (user). A text swap before the phonemes,
//! so only the text for the model changes; the words on screen and the highlight stay as they are.

/// Marks that can stand before a word and after it.
const OPEN: &[char] = &['(', '[', '{', '"', '\'', '\u{201C}', '\u{2018}'];
const SHUT: &[char] = &[')', ']', '}', '"', '\'', '.', ',', ';', ':', '!', '?', '\u{201D}', '\u{2019}', '\u{2026}'];

/// A word of the text cut into the marks before it, the word, and the marks and white space after it.
struct Part<'a> {
    lead: &'a str,
    core: &'a str,
    tail: &'a str,
}

fn parts(piece: &str) -> Part<'_> {
    let word = piece.trim_end_matches(char::is_whitespace);
    let start = word.len() - word.trim_start_matches(OPEN).len();
    let end = start + word[start..].trim_end_matches(SHUT).len();
    Part { lead: &piece[..start], core: &piece[start..end], tail: &piece[end..] }
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The text with each form below spelled as it is said.
pub fn fix(text: &str) -> String {
    let words: Vec<Part> = text.split_inclusive(char::is_whitespace).map(parts).collect();
    let mut said: Vec<String> = words.iter().map(|w| w.core.to_owned()).collect();
    units(&words, &mut said);
    fractions(&words, &mut said);
    let mut out = String::with_capacity(text.len() + 16);
    for (w, s) in words.iter().zip(&said) {
        out.push_str(w.lead);
        out.push_str(s);
        out.push_str(w.tail);
    }
    out
}

/// Unit as written, one of it, more of it. Case counts. Left out as they mean other things too: `m`, `in`, `l`, `s`.
const UNITS: &[(&str, &str, &str)] = &[
    ("km", "kilometre", "kilometres"),
    ("cm", "centimetre", "centimetres"),
    ("mm", "millimetre", "millimetres"),
    ("kg", "kilogram", "kilograms"),
    ("g", "gram", "grams"),
    ("mg", "milligram", "milligrams"),
    ("ml", "millilitre", "millilitres"),
    ("km/h", "kilometre per hour", "kilometres per hour"),
    ("kph", "kilometre per hour", "kilometres per hour"),
    ("mph", "mile per hour", "miles per hour"),
    ("°C", "degree Celsius", "degrees Celsius"),
    ("°F", "degree Fahrenheit", "degrees Fahrenheit"),
    ("ft", "foot", "feet"),
    ("lb", "pound", "pounds"),
    ("lbs", "pound", "pounds"),
    ("oz", "ounce", "ounces"),
    ("KB", "kilobyte", "kilobytes"),
    ("MB", "megabyte", "megabytes"),
    ("GB", "gigabyte", "gigabytes"),
    ("TB", "terabyte", "terabytes"),
    ("Hz", "hertz", "hertz"),
    ("kHz", "kilohertz", "kilohertz"),
    ("MHz", "megahertz", "megahertz"),
    ("GHz", "gigahertz", "gigahertz"),
    ("kW", "kilowatt", "kilowatts"),
    ("ms", "millisecond", "milliseconds"),
];

/// A number as written: digits with `,` and `.` inside, a minus before them.
fn is_number(s: &str) -> bool {
    let s = s.strip_prefix(['-', '\u{2212}']).unwrap_or(s);
    s.starts_with(|c: char| c.is_ascii_digit())
        && s.ends_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.')
}

fn unit(name: &str, number: &str) -> Option<&'static str> {
    UNITS.iter().find(|u| u.0 == name).map(|u| if number == "1" { u.1 } else { u.2 })
}

/// `5km` and `5 km`: five kilometres.
fn units(words: &[Part], said: &mut [String]) {
    for i in 0..said.len() {
        let core = words[i].core;
        if i > 0 && is_number(words[i - 1].core) && words[i - 1].tail.trim().is_empty() && words[i].lead.is_empty() {
            if let Some(u) = unit(core, words[i - 1].core) {
                said[i] = u.to_owned();
                continue;
            }
        }
        // Joined: the number ends where the first letter or `°` stands.
        let Some(at) = core.find(|c: char| c.is_alphabetic() || c == '°') else { continue };
        let (number, name) = core.split_at(at);
        if is_number(number) {
            if let Some(u) = unit(name, number) {
                said[i] = format!("{number} {u}");
            }
        }
    }
}

/// The word of `n` parts out of `d`: a half, three quarters, two thirds.
fn fraction(n: u32, d: u32) -> Option<String> {
    let one = match d {
        2 => "half",
        3 => "third",
        4 => "quarter",
        5 => "fifth",
        6 => "sixth",
        7 => "seventh",
        8 => "eighth",
        9 => "ninth",
        10 => "tenth",
        _ => return None,
    };
    if n == 0 || n >= d {
        return None;
    }
    if n == 1 {
        let a = if d == 8 { "an" } else { "a" };
        return Some(format!("{a} {one}"));
    }
    let many = if d == 2 { "halves".to_owned() } else { format!("{one}s") };
    Some(format!("{n} {many}"))
}

fn sign(c: char) -> Option<(u32, u32)> {
    Some(match c {
        '½' => (1, 2),
        '⅓' => (1, 3),
        '⅔' => (2, 3),
        '¼' => (1, 4),
        '¾' => (3, 4),
        '⅕' => (1, 5),
        '⅛' => (1, 8),
        '⅜' => (3, 8),
        '⅝' => (5, 8),
        '⅞' => (7, 8),
        _ => return None,
    })
}

/// `3/4`, `¾` and `2½`: three quarters, two and a half. `24/7` and `9/11` are not fractions (the top is not under the bottom, or
/// the bottom is over ten).
fn fractions(words: &[Part], said: &mut [String]) {
    for i in 0..said.len() {
        let whole = i > 0 && is_digits(words[i - 1].core) && words[i - 1].tail.trim().is_empty();
        let and = |f: String, whole: bool| if whole { format!("and {f}") } else { f };
        let core = words[i].core;
        if let Some((n, d)) = core.split_once('/') {
            if is_digits(n) && is_digits(d) {
                if let Some(f) = n.parse::<u32>().ok().zip(d.parse::<u32>().ok()).and_then(|(n, d)| fraction(n, d)) {
                    said[i] = and(f, whole);
                }
            }
            continue;
        }
        let Some(at) = core.find(|c: char| sign(c).is_some()) else { continue };
        let Some(c) = core[at..].chars().next() else { continue };
        let Some(f) = sign(c).and_then(|(n, d)| fraction(n, d)) else { continue };
        let (before, after) = (&core[..at], &core[at + c.len_utf8()..]);
        let mut new = before.to_owned();
        if !new.is_empty() {
            new.push(' ');
        }
        new.push_str(&and(f, whole || before.ends_with(|c: char| c.is_ascii_digit())));
        if !after.is_empty() {
            new.push(' ');
            new.push_str(after);
        }
        said[i] = new;
    }
}
