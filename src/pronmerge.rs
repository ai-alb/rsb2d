//! What changes the pronunciation list as a whole (`rsb` `pronbox/merge.rs`): an LLM answer, an imported file and their undo.

use std::collections::{HashMap, HashSet};

use crate::db::Db;
use crate::prons::{fault, filled, List};
use crate::{pron, pronpaste, pronscan};

#[derive(Default)]
pub struct Merge {
    /// The word of a pressed row `LLM` button, as words are compared: the next paste may change its rule.
    pub asked: Option<String>,
    /// The rows that an LLM answer made or changed and the user has not played or edited since: they show `new`.
    pub news: HashSet<u64>,
    /// The undo is that of an import, not of a paste.
    pub imported: bool,
    /// The rows that the last paste or import added: undo takes them out again.
    undo: Vec<u64>,
    /// The rows that the last paste or import changed, with what they said before: undo puts it back.
    replaced: Vec<(u64, String, Option<(String, String)>)>,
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
        self.merge.replaced.push((id, old.text().to_owned(), row.kept.clone()));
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
            self.merge.imported = true;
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

    /// Adds the rules of an LLM answer: one line per word. A row without "spoken as" is filled. A word that has a rule keeps
    /// it (yours wins), except the word of a pressed row `LLM` button. A line with a fault is refused. A whole answer (with
    /// `END`) also marks the other words of the last copy as checked. Gives what was done.
    pub fn paste(&mut self, text: &str, db: Option<&Db>) -> Result<String, String> {
        if text.trim_start().starts_with(pronscan::HEADER) {
            return Ok("That is the prompt. Copy the answer of the LLM, then press LLM paste.".to_owned());
        }
        let lines = pronpaste::answer_lines(text);
        let ended = pronpaste::ended(text);
        if lines.is_empty() && !ended {
            return Ok("Nothing to add: the text has no lines like word = spoken as.".to_owned());
        }
        // A paste ends the question of an import: its undo must not mix with that of the paste.
        self.merge.differ.clear();
        let answered: HashSet<String> = lines.iter().map(|(word, _)| pron::same(word)).collect();
        let have = self.have();
        let mut seen = HashSet::new();
        let (mut add, mut fill, mut change) = (Vec::new(), Vec::new(), Vec::new());
        let (mut there, mut refused, mut unsure) = (0usize, 0usize, 0usize);
        let mut first: Option<String> = None;
        for (word, said) in lines {
            if pronpaste::unsure(&said) {
                unsure += 1;
                continue;
            }
            let key = pron::same(&word);
            let mine = have.get(&key);
            let open = mine.is_none_or(|(_, now)| now.is_empty() || (self.merge.asked.as_ref() == Some(&key) && *now != said));
            if !open || seen.contains(&key) {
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
            seen.insert(key);
            match mine {
                None => add.push((word, said)),
                Some((id, now)) if now.is_empty() => fill.push((*id, said)),
                Some((id, _)) => change.push((*id, said)),
            }
        }
        if self.merge.asked.as_ref().is_some_and(|w| answered.contains(w)) {
            self.merge.asked = None;
        }
        let (count, changed) = (add.len() + fill.len(), change.len());
        if count + changed > 0 {
            self.merge.undo.clear();
            self.merge.replaced.clear();
            self.merge.imported = false;
            for (word, said) in add {
                let id = self.add(&word, &said);
                self.merge.undo.push(id);
                self.merge.news.insert(id);
            }
            for (id, said) in fill.into_iter().chain(change) {
                self.merge.news.insert(id);
                self.set_said(id, &said);
            }
            self.dirty = true;
        }
        let mut note = format!("Added {count} {}", rules(count));
        if changed > 0 {
            note.push_str(&format!(", changed {changed}"));
        }
        if there > 0 {
            note.push_str(&format!(", {there} already there"));
        }
        if refused > 0 {
            note.push_str(&format!(", refused {refused}"));
        }
        if unsure > 0 {
            note.push_str(&format!(", {unsure} unsure (asked again later)"));
        }
        note.push('.');
        if let Some(first) = first {
            note.push_str(&format!(" First refused: {first}"));
        }
        if let Some(db) = db.filter(|_| ended) {
            let right = pronscan::mark_checked(db, &answered)?;
            if right > 0 {
                note.push_str(&format!(" {right} other copied words marked as checked."));
            }
        }
        Ok(note)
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
        self.merge.imported = true;
        format!("Changed {count} {} to the file's.", rules(count))
    }

    /// Takes out what the last paste or import added and puts back what it changed (rows still on the list).
    pub fn undo_last(&mut self) -> String {
        let mut back = 0usize;
        for (id, said, kept) in std::mem::take(&mut self.merge.replaced) {
            if let Some(row) = self.rows.iter_mut().find(|r| r.id == id) {
                row.said = filled(&said);
                row.kept = kept;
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
