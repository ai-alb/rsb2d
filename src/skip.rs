//! The user's skip list, `skip.txt` in the data folder: text not to be read from other apps, one piece a line.
//! It is matched without regard to case or white space, since a web page hands a line over in parts.

use std::path::PathBuf;

use crate::db::Db;

/// What a new list holds: what it is for, and the footer line it was asked for.
const NEW: &str = "# Text not to be read from other apps, one piece a line. Lines starting with # are notes.\r\n\
Claude is AI and can make mistakes. Please double-check responses.\r\n";

/// The list's file, made first if there is none.
pub fn file() -> std::io::Result<PathBuf> {
    let folder = Db::folder();
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("skip.txt");
    if !file.try_exists()? {
        std::fs::write(&file, NEW)?;
    }
    Ok(file)
}

/// `text` without the pieces on the list. A list that cannot be read takes nothing out.
pub fn cut(text: String) -> String {
    match file().and_then(std::fs::read_to_string) {
        Ok(list) => without(text, &list),
        Err(_) => text,
    }
}

fn without(mut text: String, list: &str) -> String {
    for line in list.trim_start_matches('\u{feff}').lines().filter(|line| !line.starts_with('#')) {
        let wanted: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
        if wanted.is_empty() {
            continue;
        }
        // the letters of the text without white space, each with its bytes in `text`
        let had: Vec<(char, usize, usize)> = text
            .char_indices()
            .filter(|(_, c)| !c.is_whitespace())
            .flat_map(|(at, c)| c.to_lowercase().map(move |low| (low, at, at + c.len_utf8())))
            .collect();
        let mut kept = String::with_capacity(text.len());
        let (mut from, mut i) = (0, 0);
        while i + wanted.len() <= had.len() {
            if wanted.iter().zip(&had[i..]).all(|(w, h)| *w == h.0) {
                // a letter whose small form is two can end one match and begin the next
                kept.push_str(&text[from..had[i].1.max(from)]);
                from = had[i + wanted.len() - 1].2;
                i += wanted.len();
            } else {
                i += 1;
            }
        }
        if from > 0 {
            kept.push_str(&text[from..]);
            text = kept;
        }
    }
    text
}
