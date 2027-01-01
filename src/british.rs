//! British reading of what the html has no rule for, as the words a British reader says (user). A text swap before the phonemes,
//! so only the text for the model changes; the words on screen and the highlight stay as they are.

/// Marks that can stand before a word and after it.
const OPEN: &[char] = &['(', '[', '{', '"', '\'', '\u{201C}', '\u{2018}'];
const SHUT: &[char] = &[')', ']', '}', '"', '\'', '.', ',', ';', ':', '!', '?', '\u{201D}', '\u{2019}', '\u{2026}'];

/// A word of the text cut into the marks before it, the word, and the marks and white space after it.
pub struct Part<'a> {
    pub lead: &'a str,
    pub core: &'a str,
    pub tail: &'a str,
}

fn parts(piece: &str) -> Part<'_> {
    let word = piece.trim_end_matches(char::is_whitespace);
    let start = word.len() - word.trim_start_matches(OPEN).len();
    let end = start + word[start..].trim_end_matches(SHUT).len();
    Part { lead: &piece[..start], core: &piece[start..end], tail: &piece[end..] }
}

pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The words of the text and what each is said as.
fn swap(text: &str) -> (Vec<Part<'_>>, Vec<String>) {
    let words: Vec<Part> = text.split_inclusive(char::is_whitespace).map(parts).collect();
    let mut said: Vec<String> = words.iter().map(|w| w.core.to_owned()).collect();
    web(&words, &mut said);
    phones(&words, &mut said);
    dates(&words, &mut said);
    money(&words, &mut said);
    units(&words, &mut said);
    fractions(&words, &mut said);
    crate::signs::fix(&words, &mut said);
    (words, said)
}

/// What each word of `text` that holds a letter or a digit is said as, its marks kept. For the word times: a word can be said as
/// several (`June` after `3`, `km` after `5`), which the word alone does not tell. A sign said as words (`=`) goes with the
/// word before it, which keeps the highlight on that word while the sign is said.
pub fn each(text: &str) -> Vec<String> {
    let (words, said) = swap(text);
    let mut out: Vec<String> = Vec::new();
    for (w, s) in words.iter().zip(&said) {
        if w.core.chars().any(char::is_alphanumeric) {
            out.push(format!("{}{s}{}", w.lead, w.tail.trim_end()));
        } else if w.core != s {
            if let Some(last) = out.last_mut() {
                last.push(' ');
                last.push_str(s);
            }
        }
    }
    out
}

/// The text with each form below spelled as it is said.
pub fn fix(text: &str) -> String {
    let (words, said) = swap(text);
    let mut out = String::with_capacity(text.len() + 16);
    for (w, s) in words.iter().zip(&said) {
        out.push_str(w.lead);
        out.push_str(s);
        out.push_str(w.tail);
    }
    out
}

/// Ends of a host name. A file name (`main.rs`) has none of them.
const ENDS: [&str; 10] = ["com", "org", "net", "uk", "io", "gov", "edu", "ai", "dev", "app"];

/// The host of a web or mail address has one of the ends.
fn host(s: &str) -> bool {
    let host = s.split(['/', '?', '#', ':']).next().unwrap_or("");
    host.rsplit_once('.').is_some_and(|(name, end)| !name.is_empty() && ENDS.contains(&end))
}

/// `https://www.bbc.co.uk/news` is "w w w dot bbc dot co dot U K slash news", `a@b.com` is "a at b dot com".
fn address(s: &str) -> Option<String> {
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
    let bare = rest.unwrap_or(s);
    let mail = bare.split_once('@').is_some_and(|(name, at)| !name.is_empty() && host(at));
    if rest.is_none() && !bare.starts_with("www.") && !mail && !host(bare) {
        return None;
    }
    let mut out = String::with_capacity(bare.len() * 2);
    for (k, piece) in bare.trim_end_matches('/').split_inclusive(['.', '/', '@', '-', '_']).enumerate() {
        let mark = piece.chars().last().filter(|c| matches!(c, '.' | '/' | '@' | '-' | '_'));
        let word = &piece[..piece.len() - mark.map_or(0, char::len_utf8)];
        if k > 0 {
            out.push(' ');
        }
        out.push_str(match word {
            "www" => "w w w",
            "uk" => "U K",
            w => w,
        });
        out.push_str(match mark {
            Some('.') => " dot",
            Some('/') => " slash",
            Some('@') => " at",
            Some('-') => " dash",
            Some('_') => " underscore",
            _ => "",
        });
    }
    Some(out)
}

/// Web and mail addresses.
fn web(words: &[Part], said: &mut [String]) {
    for (w, s) in words.iter().zip(said.iter_mut()) {
        if let Some(new) = address(w.core) {
            *s = new;
        }
    }
}

/// The digits of a phone number as said: `0` is "oh", two alike are "double".
fn figures(digits: &str) -> String {
    const NAMES: [&str; 10] = ["oh", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
    let d: Vec<usize> = digits.chars().filter_map(|c| c.to_digit(10)).map(|n| n as usize).collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < d.len() {
        if d.get(i + 1) == Some(&d[i]) {
            out.push(format!("double {}", NAMES[d[i]]));
            i += 2;
        } else {
            out.push(NAMES[d[i]].to_owned());
            i += 1;
        }
    }
    out.join(" ")
}

/// A UK phone number, in one word or in groups: it starts with `0` or `+` and has 10 to 13 digits. A comma stands between the
/// groups, for the pause.
fn phones(words: &[Part], said: &mut [String]) {
    let group = |s: &str| is_digits(s.strip_prefix('+').unwrap_or(s));
    let mut i = 0;
    while i < words.len() {
        let first = words[i].core;
        if !group(first) || !first.starts_with(['0', '+']) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < words.len() && words[end - 1].tail.trim().is_empty() && words[end].lead.is_empty() && is_digits(words[end].core) {
            end += 1;
        }
        let count: usize = words[i..end].iter().map(|w| w.core.chars().filter(char::is_ascii_digit).count()).sum();
        if (10..=13).contains(&count) {
            for (k, w) in words.iter().enumerate().take(end).skip(i) {
                let plus = if w.core.starts_with('+') { "plus " } else { "" };
                let comma = if k + 1 < end { "," } else { "" };
                said[k] = format!("{plus}{}{comma}", figures(w.core));
            }
        }
        i = end;
    }
}

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The full name of a month written with its capital, long or short.
fn month(s: &str) -> Option<&'static str> {
    if s == "Sept" {
        return Some("September");
    }
    MONTHS.iter().position(|m| *m == s).or_else(|| SHORT.iter().position(|m| *m == s)).map(|i| MONTHS[i])
}

/// A day of a month, `3` or `3rd`, as the ordinal written: `3rd`.
fn day(s: &str) -> Option<String> {
    let digits = s.trim_end_matches(|c: char| c.is_ascii_lowercase());
    if !is_digits(digits) || digits.len() > 2 || !["", "st", "nd", "rd", "th"].contains(&&s[digits.len()..]) {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    let end = match n {
        1 | 21 | 31 => "st",
        2 | 22 => "nd",
        3 | 23 => "rd",
        4..=30 => "th",
        _ => return None,
    };
    Some(format!("{n}{end}"))
}

/// `03/06/2027` (day first) and `2027-06-03`: the 3rd of June 2027.
fn numeric_date(s: &str) -> Option<String> {
    let cut: Vec<&str> = s.split(['/', '-', '.']).collect();
    let sep = s.chars().find(|c| !c.is_ascii_digit())?;
    if cut.len() != 3 || cut.iter().any(|p| !is_digits(p)) || s.chars().any(|c| !c.is_ascii_digit() && c != sep) {
        return None;
    }
    let (d, m, y) = if cut[0].len() == 4 && sep == '-' {
        (cut[2], cut[1], cut[0])
    } else if cut[2].len() == 4 {
        (cut[0], cut[1], cut[2])
    } else {
        return None;
    };
    let m: usize = m.parse().ok()?;
    Some(format!("the {} of {} {y}", day(d)?, MONTHS.get(m.checked_sub(1)?)?))
}

/// `3 June` is "the 3rd of June", `June 3` is "June the 3rd", as a British reader says them.
fn dates(words: &[Part], said: &mut [String]) {
    let joined = |i: usize| words[i].tail.trim().is_empty() && words[i + 1].lead.is_empty();
    let the = |i: usize| i > 0 && words[i - 1].core.eq_ignore_ascii_case("the");
    for i in 0..said.len() {
        if let Some(date) = numeric_date(words[i].core) {
            said[i] = if the(i) { date.trim_start_matches("the ").to_owned() } else { date };
            continue;
        }
        if i + 1 >= said.len() || !joined(i) {
            continue;
        }
        let (a, b) = (words[i].core, words[i + 1].core);
        if let (Some(d), Some(m)) = (day(a), month(b)) {
            let lead = if the(i) { "" } else { "the " };
            said[i] = format!("{lead}{d} of");
            said[i + 1] = m.to_owned();
        } else if let (Some(m), Some(d)) = (month(a), day(b)) {
            // `3 March 5 miles`: the day before the month wins.
            if !(i > 0 && day(words[i - 1].core).is_some() && joined(i - 1)) {
                said[i] = m.to_owned();
                said[i + 1] = format!("the {d}");
            }
        }
    }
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
    ("sec", "second", "seconds"),
    ("secs", "second", "seconds"),
    ("min", "minute", "minutes"),
    ("mins", "minute", "minutes"),
    ("hr", "hour", "hours"),
    ("hrs", "hour", "hours"),
    ("yr", "year", "years"),
    ("yrs", "year", "years"),
    ("m\u{b2}", "square metre", "square metres"),
    ("km\u{b2}", "square kilometre", "square kilometres"),
    ("cm\u{b2}", "square centimetre", "square centimetres"),
    ("m\u{b3}", "cubic metre", "cubic metres"),
    ("kWh", "kilowatt hour", "kilowatt hours"),
    ("mAh", "milliamp hour", "milliamp hours"),
    ("Mbps", "megabit per second", "megabits per second"),
    ("Gbps", "gigabit per second", "gigabits per second"),
    ("fps", "frame per second", "frames per second"),
    ("rpm", "revolution per minute", "revolutions per minute"),
    ("dB", "decibel", "decibels"),
];

/// A number as written: digits with `,` and `.` inside, a minus before them.
fn is_number(s: &str) -> bool {
    let s = s.strip_prefix(['-', '\u{2212}']).unwrap_or(s);
    s.starts_with(|c: char| c.is_ascii_digit())
        && s.ends_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.')
}

/// Nouns that a measure after `the` describes: `the 5km run`.
const NOUNS: [&str; 16] =
    ["run", "race", "walk", "ride", "trip", "drive", "hike", "journey", "swim", "radius", "limit", "bag", "box", "pack", "bottle", "screen"];

/// The number at `i` follows `a` or `an`, so the amount describes a noun: `a 5km run`, `a £2bn deal`.
fn after_a(words: &[Part], i: usize) -> bool {
    i > 0
        && (words[i - 1].core.eq_ignore_ascii_case("a") || words[i - 1].core.eq_ignore_ascii_case("an"))
        && words[i - 1].tail.trim().is_empty()
        && words[i].lead.is_empty()
}

/// The word after `i` in the same phrase is one of `list`.
fn next_is(words: &[Part], i: usize, list: &[&str]) -> bool {
    words[i].tail.trim().is_empty() && words.get(i + 1).is_some_and(|w| w.lead.is_empty() && list.contains(&w.core))
}

/// The unit as said: one of it for `1`, or when the measure (number at `from`, unit at `to`) describes a noun.
fn unit(words: &[Part], from: usize, to: usize, name: &str, number: &str) -> Option<&'static str> {
    let u = UNITS.iter().find(|u| u.0 == name)?;
    let the = from > 0 && words[from - 1].core.eq_ignore_ascii_case("the") && next_is(words, to, &NOUNS);
    Some(if number == "1" || the || after_a(words, from) { u.1 } else { u.2 })
}

/// `5km` and `5 km`: five kilometres. `a 5km run`: a five kilometre run.
fn units(words: &[Part], said: &mut [String]) {
    for i in 0..said.len() {
        let core = words[i].core;
        if i > 0 && is_number(words[i - 1].core) && words[i - 1].tail.trim().is_empty() && words[i].lead.is_empty() {
            if let Some(u) = unit(words, i - 1, i, core, words[i - 1].core) {
                said[i] = u.to_owned();
                continue;
            }
        }
        // Joined: the number ends where the first letter or `°` stands.
        let Some(at) = core.find(|c: char| c.is_alphabetic() || c == '°') else { continue };
        let (number, name) = core.split_at(at);
        if is_number(number) {
            if let Some(u) = unit(words, i, i, name, number) {
                said[i] = format!("{number} {u}");
            }
        }
    }
}

/// Short sizes joined to a number. `m` and `k` alone are millions and thousands only as said below.
const SIZES: [(&str, &str); 9] = [
    ("k", "thousand"),
    ("K", "thousand"),
    ("m", "million"),
    ("M", "million"),
    ("mn", "million"),
    ("b", "billion"),
    ("B", "billion"),
    ("bn", "billion"),
    ("tn", "trillion"),
];

/// `£2.5bn` is "two point five billion pounds", `a £2bn deal` "a two billion pound deal", `10k` "ten thousand", `a 5k run` "a five
/// K run". Without a money sign `m` is left (metres) and so are `K` (`4K`) and `b`.
fn money(words: &[Part], said: &mut [String]) {
    for i in 0..said.len() {
        let core = words[i].core;
        let (sign, coin) = match core.chars().next() {
            Some('$') => ("$", "dollar"),
            Some('\u{a3}') => ("\u{a3}", "pound"),
            Some('\u{20ac}') => ("\u{20ac}", "euro"),
            _ => ("", ""),
        };
        let rest = &core[sign.len()..];
        let Some(at) = rest.find(char::is_alphabetic) else { continue };
        let (number, size) = rest.split_at(at);
        let Some(&(_, name)) = SIZES.iter().find(|s| s.0 == size) else { continue };
        if !is_number(number) {
            continue;
        }
        if sign.is_empty() {
            if size == "k" && next_is(words, i, &["run", "race", "walk"]) {
                said[i] = format!("{number} K");
                continue;
            }
            if !["k", "mn", "bn", "tn"].contains(&size) {
                continue;
            }
        }
        said[i] = if !sign.is_empty() && after_a(words, i) {
            format!("{number} {name} {coin}")
        } else {
            format!("{sign}{number} {name}")
        };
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
