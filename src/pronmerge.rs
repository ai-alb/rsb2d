//! What changes the pronunciation list as a whole (`rsb` `pronbox/merge.rs`): an imported file and its undo.

use std::collections::{HashMap, HashSet};

use crate::pron;
use crate::prons::{fault, filled, List};

#[derive(Default)]
pub struct Merge {
    /// The rows that the last import added: undo takes them out again.
    undo: Vec<u64>,
    /// The rows that the last import changed, with what they said before: undo puts it back.
    replaced: Vec<(u64, String)>,
    /// Rows that the imported file says otherwise, with what it says: waiting for `Keep mine` or `Use file`.
    differ: Vec<(u64, String)>,
    /// That import added nothing, so `Use file` starts a new undo.
    fresh: bool,
}

impl Merge {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || !self.replaced.is_empty()
    }

    pub fn asking(&self) -> bool {
        !self.differ.is_empty()
    }
}

fn rules(n: usize) -> &'static str {
    if n == 1 {
        "rule"
    } else {
        "rules"
    }
}

impl List {
    /// Each word of the rows, as words are compared, with its row and what it says.
    fn have(&self) -> HashMap<String, (u64, String)> {
        let mut have = HashMap::new();
        for row in &self.rows {
            have.entry(pron::same(row.word.text())).or_insert_with(|| (row.id, row.said.text().trim().to_owned()));
        }
        have
    }

    /// Changes what a row says and keeps the old text for the undo. False: the row is gone.
    fn set_said(&mut self, id: u64, said: &str) -> bool {
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id) else { return false };
        let old = std::mem::replace(&mut row.said, filled(said));
        self.merge.replaced.push((id, old.text().to_owned()));
        true
    }

    /// Adds the rules of an imported file. A new word is added, a row without "spoken as" is filled, the same rule is left, a
    /// line with a fault is refused. A word with another rule here waits for `Keep mine` / `Use file`. Gives what was done.
    pub fn import(&mut self, text: &str) -> String {
        let found = pron::parse(text);
        if found.is_empty() {
            return "Nothing to add: the file has no lines like word = spoken as.".to_owned();
        }
        let have = self.have();
        let mut seen = HashSet::new();
        let (mut add, mut fill, mut differ) = (Vec::new(), Vec::new(), Vec::new());
        let (mut there, mut refused) = (0usize, 0usize);
        // The first refused line and the first word that differs, for the note.
        let (mut first, mut example): (Option<String>, Option<String>) = (None, None);
        for (word, said) in found {
            let key = pron::same(&word);
            // The file has the word twice: its first line counts.
            if !seen.insert(key.clone()) {
                continue;
            }
            let mine = have.get(&key);
            if mine.is_some_and(|(_, now)| *now == said) {
                there += 1;
                continue;
            }
            if let Some(why) = fault(&word, &said, self.known.as_ref()) {
                refused += 1;
                if first.is_none() {
                    first = Some(format!("{word} ({why})"));
                }
                continue;
            }
            match mine {
                None => add.push((word, said)),
                Some((id, now)) if now.is_empty() => fill.push((*id, said)),
                Some((id, now)) => {
                    if example.is_none() {
                        example = Some(format!("{word}: yours {now}, file {said}"));
                    }
                    differ.push((*id, said));
                }
            }
        }
        let count = add.len() + fill.len();
        if count > 0 {
            self.merge.undo.clear();
            self.merge.replaced.clear();
            for (word, said) in add {
                let id = self.add(&word, &said);
                self.merge.undo.push(id);
            }
            for (id, said) in fill {
                self.set_said(id, &said);
            }
            self.dirty = true;
        }
        let mut note = format!("Added {count} {}", rules(count));
        if there > 0 {
            note.push_str(&format!(", {there} already there"));
        }
        if refused > 0 {
            note.push_str(&format!(", refused {refused}"));
        }
        note.push('.');
        if let Some(example) = example {
            note.push_str(&format!(" {} with another rule here, first {example}.", differ.len()));
        } else if let Some(first) = first {
            note.push_str(&format!(" First refused: {first}"));
        }
        self.merge.fresh = count == 0;
        self.merge.differ = differ;
        note
    }

    /// `Keep mine`.
    pub fn keep_mine(&mut self) -> String {
        self.merge.differ.clear();
        "Kept yours.".to_owned()
    }

    /// `Use file`: the rows that differ take what the imported file says.
    pub fn use_file(&mut self) -> String {
        if std::mem::take(&mut self.merge.fresh) {
            self.merge.undo.clear();
            self.merge.replaced.clear();
        }
        let mut count = 0usize;
        for (id, said) in std::mem::take(&mut self.merge.differ) {
            if self.set_said(id, &said) {
                count += 1;
            }
        }
        self.dirty |= count > 0;
        format!("Changed {count} {} to the file's.", rules(count))
    }

    /// Takes out what the last import added and puts back what it changed (rows still on the list).
    pub fn undo_last(&mut self) -> String {
        let mut back = 0usize;
        for (id, said) in std::mem::take(&mut self.merge.replaced) {
            if let Some(row) = self.rows.iter_mut().find(|r| r.id == id) {
                row.said = filled(&said);
                back += 1;
            }
        }
        let ids: HashSet<u64> = std::mem::take(&mut self.merge.undo).into_iter().collect();
        let before = self.rows.len();
        self.rows.retain(|r| !ids.contains(&r.id));
        let gone = before - self.rows.len();
        self.merge.differ.clear();
        self.dirty |= gone > 0 || back > 0;
        let mut note = format!("Removed {gone} {}.", rules(gone));
        if back > 0 {
            note.push_str(&format!(" Put back {back}."));
        }
        note
    }
}
