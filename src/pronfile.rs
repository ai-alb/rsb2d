//! Read aloud: the pronunciation list as a `.txt` file (`design.md` D3, Rules file): the file dialogs, reading and writing.
//! One `word = spoken as` per line, as the html writes it. What an imported line does to the list is in `pronmerge.rs`.

use std::path::Path;

use windows::Win32::Foundation::HWND;

use crate::dialog;

/// The largest file taken (as the html).
const MOST_BYTES: u64 = 200_000;

/// Asks for a file and reads it, without a byte order mark. None: cancelled.
pub fn pick(owner: HWND) -> Option<Result<String, String>> {
    let path = dialog::open_text(owner)?;
    Some(read(&path))
}

fn read(path: &Path) -> Result<String, String> {
    let fail = |e: std::io::Error| format!("Could not read that file: {e}");
    if std::fs::metadata(path).map_err(fail)?.len() > MOST_BYTES {
        return Err("That file is too big for a pronunciation list.".to_owned());
    }
    let text = std::fs::read_to_string(path).map_err(fail)?;
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

/// Asks where to and writes `lines` (one rule each). None: cancelled.
pub fn save(owner: HWND, lines: &str) -> Option<Result<(), String>> {
    let path = dialog::save_text(owner, "pronunciations.txt")?;
    let text = lines.replace('\n', "\r\n");
    Some(std::fs::write(&path, text).map_err(|e| format!("Could not write that file: {e}")))
}
