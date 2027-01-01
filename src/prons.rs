//! The rows of the pronunciation list for all books (`rsb` `pronbox.rs`): read, checked, written. No drawing.

use std::collections::HashSet;
use std::path::Path;

use crate::db::Db;
use crate::editor::Editor;
use crate::g2p::{self, Json};
use crate::pron;

pub struct Row {
    /// Stays with the row when others are removed.
    pub id: u64,
    pub word: Editor,
    pub said: Editor,
    /// The rule of this row as it was last stored: it stays while what the boxes hold now cannot be.
    pub kept: Option<(String, String)>,
}

#[derive(Default)]
pub struct List {
    pub rows: Vec<Row>,
    /// The phonemes the voice has; None: its `config.json` could not be read, so none is refused.
    pub known: Option<HashSet<char>>,
    /// `rows` differ from what is stored.
    pub dirty: bool,
    /// The stored list was read: only then is it written over.
    loaded: bool,
    next: u64,
    pub merge: crate::pronmerge::Merge,
}

/// A text box holding `text`.
pub fn filled(text: &str) -> Editor {
    let mut e = Editor::default();
    e.replace(text);
    e
}

fn spaced(word: &str) -> String {
    word.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The phonemes of the voice in `folder`.
fn phonemes(folder: &Path) -> Option<HashSet<char>> {
    let text = std::fs::read_to_string(folder.join("config.json")).ok()?;
    let Json::Obj(mut config) = g2p::read(&text) else { return None };
    let Json::Obj(vocab) = config.remove("vocab")? else { return None };
    Some(vocab.keys().filter_map(|k| k.chars().next()).collect())
}

/// Why a row with both sides filled cannot be saved.
pub fn fault(word: &str, said: &str, known: Option<&HashSet<char>>) -> Option<String> {
    if word.contains('=') || word.starts_with('#') {
        return Some("A word cannot hold = or start with #.".to_owned());
    }
    if !said.starts_with('/') {
        return None;
    }
    let Some(inner) = said.strip_prefix('/').and_then(|s| s.strip_suffix('/')).map(str::trim).filter(|s| !s.is_empty()) else {
        return Some("Phonemes go between two slashes.".to_owned());
    };
    let known = known?;
    inner.chars().find(|c| *c != ' ' && !known.contains(c)).map(|c| format!("The voice has no sound \u{201C}{c}\u{201D}."))
}

impl List {
    /// Reads the stored list; `folder`: the voice folder.
    pub fn load(&mut self, db: Option<&Db>, folder: &Path) -> Result<(), String> {
        self.known = phonemes(folder);
        // a change that could not be written stays
        if self.dirty {
            return Ok(());
        }
        self.rows.clear();
        self.merge = Default::default();
        self.loaded = false;
        let Some(db) = db else { return Ok(()) };
        let text = db.setting(pron::GLOBAL).map_err(|e| format!("Cannot read the pronunciation list: {e}"))?.unwrap_or_default();
        for (word, said) in pron::parse(&text) {
            self.add(&word, &said);
            if let Some(row) = self.rows.last_mut() {
                row.kept = Some((word, said));
            }
        }
        self.loaded = true;
        Ok(())
    }

    pub fn ready(&self) -> bool {
        self.loaded
    }

    pub fn add(&mut self, word: &str, said: &str) -> u64 {
        self.next += 1;
        self.rows.push(Row { id: self.next, word: filled(word), said: filled(said), kept: None });
        self.next
    }

    /// The row of `word`: the one that has it, else a new one.
    pub fn place(&mut self, word: &str) -> u64 {
        let key = pron::same(word);
        match self.rows.iter().find(|r| pron::same(r.word.text()) == key) {
            Some(row) => row.id,
            None => self.add(word, ""),
        }
    }

    /// The fault of each row. A word that an earlier row has is one too.
    pub fn faults(&self) -> Vec<Option<String>> {
        let mut seen = HashSet::new();
        self.rows
            .iter()
            .map(|row| {
                let word = spaced(row.word.text());
                let said = row.said.text().trim();
                if word.is_empty() || said.is_empty() {
                    return None;
                }
                let found = fault(&word, said, self.known.as_ref());
                if found.is_none() && !seen.insert(pron::same(&word)) {
                    return Some("This word is already in the list.".to_owned());
                }
                found
            })
            .collect()
    }

    /// Writes the list if it changed: the rows with both sides filled and no fault. True when it was written.
    pub fn save(&mut self, db: Option<&Db>) -> Result<bool, String> {
        let (true, true, Some(db)) = (self.dirty, self.loaded, db) else { return Ok(false) };
        db.set_setting(pron::GLOBAL, &self.lines()).map_err(|e| format!("Cannot save the pronunciation list: {e}"))?;
        let good = self.good();
        for (row, good) in self.rows.iter_mut().zip(good) {
            if good.is_some() {
                row.kept = good;
            }
        }
        self.dirty = false;
        Ok(true)
    }

    /// The rule each row holds now: both sides filled and no fault.
    fn good(&self) -> Vec<Option<(String, String)>> {
        self.rows
            .iter()
            .zip(self.faults())
            .map(|(row, fault)| {
                let word = spaced(row.word.text());
                let said = row.said.text().trim();
                (fault.is_none() && !word.is_empty() && !said.is_empty()).then(|| (word, said.to_owned()))
            })
            .collect()
    }

    /// The list as text, one rule per line: what each row holds, else what it held when last stored (a row goes only by
    /// its delete button or an undo).
    pub fn lines(&self) -> String {
        let good = self.good();
        let mut taken: HashSet<String> = good.iter().flatten().map(|(word, _)| pron::same(word)).collect();
        let mut text = String::new();
        for (row, good) in self.rows.iter().zip(good) {
            // an old rule gives way to a row that has its word now
            let rule = good.or_else(|| row.kept.clone().filter(|(word, _)| taken.insert(pron::same(word))));
            if let Some((word, said)) = rule {
                text.push_str(&format!("{word} = {said}\n"));
            }
        }
        text
    }
}
