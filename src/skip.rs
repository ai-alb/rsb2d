//! Lines the user does not want read from other apps, kept one to a line in `skip.txt` in the data folder.

use std::path::PathBuf;

use crate::db::Db;

/// What a new list starts with: the note under a chat page's answers.
const START: &str = "# One line each. A line found in another app's text is not read. Lines starting with # are notes.\r\nClaude is AI and can make mistakes. Please double-check responses.\r\n";

/// The list's file, made if there is none.
pub fn file() -> std::io::Result<PathBuf> {
    let path = Db::folder().join("skip.txt");
    if !path.try_exists()? {
        std::fs::create_dir_all(Db::folder())?;
        std::fs::write(&path, START)?;
    }
    Ok(path)
}

/// `text` without the listed lines. Spaces, line ends and capitals make no difference: a page gives a line in parts.
pub fn cut(text: String) -> String {
    // a list that cannot be read leaves the text whole
    let Ok(list) = file().and_then(std::fs::read) else { return text };
    without(text, &decode(&list))
}

/// The list as Notepad may have saved it: UTF-16 with its mark, else UTF-8; a byte that is neither spoils only its letter.
fn decode(bytes: &[u8]) -> String {
    match bytes.strip_prefix(&[0xff, 0xfe]) {
        Some(wide) => String::from_utf16_lossy(&wide.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()),
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn without(mut text: String, list: &str) -> String {
    for line in list.trim_start_matches('\u{feff}').lines().filter(|l| !l.trim_start().starts_with('#')) {
        let key: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
        if key.is_empty() {
            continue;
        }
        // each letter of the text, spaces left out, with where it is
        let letters: Vec<(char, usize, usize)> = text
            .char_indices()
            .filter(|(_, c)| !c.is_whitespace())
            .flat_map(|(at, c)| c.to_lowercase().map(move |low| (low, at, at + c.len_utf8())))
            .collect();
        let mut kept = String::with_capacity(text.len());
        let (mut done, mut i) = (0, 0);
        while i + key.len() <= letters.len() {
            if letters[i..i + key.len()].iter().map(|l| l.0).eq(key.iter().copied()) {
                let (from, to) = (letters[i].1, letters[i + key.len() - 1].2);
                if from >= done {
                    kept.push_str(&text[done..from]);
                    done = to;
                }
                i += key.len();
            } else {
                i += 1;
            }
        }
        if done > 0 {
            kept.push_str(&text[done..]);
            text = kept;
        }
    }
    text
}
