//! The text of the box with its caret and selection; no drawing. The one-line field of `rsp2d` `searchbox.rs`, with lines.

/// `text` as the box holds it: line ends as `\n`, tabs as spaces, no other control characters.
pub fn tidy(text: &str) -> String {
    text.replace("\r\n", "\n").chars().map(|c| if c == '\r' { '\n' } else if c == '\t' { ' ' } else { c }).filter(|c| *c == '\n' || !c.is_control()).collect()
}

#[derive(Default)]
pub struct Editor {
    text: String,
    /// Byte places in `text`: the caret, and the other end of the selection (the same when there is none).
    caret: usize,
    anchor: usize,
    /// First half of a character outside the basic plane, until the second arrives.
    high: u16,
    /// Counts the changes of the text, so the layout is made again.
    version: u32,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> &str {
        let (a, b) = self.selection();
        &self.text[a..b]
    }

    /// The selection (or nothing, at the caret) becomes `with`. Line ends become `\n`, tabs spaces, other controls go.
    pub fn replace(&mut self, with: &str) {
        let clean = tidy(with);
        let (a, b) = self.selection();
        if a == b && clean.is_empty() {
            return;
        }
        self.text.replace_range(a..b, &clean);
        self.caret = a + clean.len();
        self.anchor = self.caret;
        self.version = self.version.wrapping_add(1);
    }

    /// Moves the caret; `keep` leaves the other end of the selection where it is.
    pub fn go(&mut self, to: usize, keep: bool) {
        self.caret = to.min(self.text.len());
        if !keep {
            self.anchor = self.caret;
        }
    }

    fn before(&self, at: usize) -> usize {
        self.text[..at].chars().next_back().map_or(0, |c| at - c.len_utf8())
    }

    fn after(&self, at: usize) -> usize {
        self.text[at..].chars().next().map_or(at, |c| at + c.len_utf8())
    }

    /// Left (`back`) or right; without Shift a selection closes to that end.
    pub fn step(&mut self, back: bool, keep: bool) {
        let (a, b) = self.selection();
        let to = match (a != b && !keep, back) {
            (true, true) => a,
            (true, false) => b,
            (false, true) => self.before(self.caret),
            (false, false) => self.after(self.caret),
        };
        self.go(to, keep);
    }

    /// Delete key: the selection, else the character after the caret.
    pub fn delete(&mut self) {
        let (a, b) = self.selection();
        if a == b {
            self.anchor = self.after(self.caret);
        }
        self.replace("");
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Selects the run of letters and digits (or of the rest) around `at`.
    pub fn select_word(&mut self, at: usize) {
        let kind = self.text[at..].chars().next().or_else(|| self.text[..at].chars().next_back()).map(char::is_alphanumeric);
        let same = |c: &char| Some(c.is_alphanumeric()) == kind && *c != '\n';
        self.anchor = at - self.text[..at].chars().rev().take_while(same).map(char::len_utf8).sum::<usize>();
        self.caret = at + self.text[at..].chars().take_while(same).map(char::len_utf8).sum::<usize>();
    }

    /// One UTF-16 unit of typed text (8 = Backspace, 127 = `Ctrl` + Backspace, 13 = Enter).
    pub fn type_unit(&mut self, unit: u16) {
        if (0xD800..0xDC00).contains(&unit) {
            self.high = unit;
            return;
        }
        let high = std::mem::take(&mut self.high);
        if unit == 8 || unit == 127 {
            if self.caret == self.anchor {
                self.anchor = if unit == 127 {
                    let s = self.text[..self.caret].trim_end_matches(|c: char| !c.is_alphanumeric());
                    s.trim_end_matches(char::is_alphanumeric).len()
                } else {
                    self.before(self.caret)
                };
            }
            self.replace("");
            return;
        }
        let units = if high == 0 { vec![unit] } else { vec![high, unit] };
        let text: String = char::decode_utf16(units).filter_map(Result::ok).filter(|c| *c == '\r' || !c.is_control()).collect();
        if !text.is_empty() {
            self.replace(&text);
        }
    }

    /// UTF-16 units before the byte place `at`.
    pub fn units(&self, at: usize) -> u32 {
        self.text.get(..at).unwrap_or(&self.text).encode_utf16().count() as u32
    }

    /// Byte place after `units` UTF-16 units.
    pub fn place(&self, units: u32) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n >= units {
                return i;
            }
            n += c.len_utf16() as u32;
        }
        self.text.len()
    }
}
