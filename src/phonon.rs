//! The second voice, Phonon (`design.md` D42): the user's own cloned voice through the vendored `ptts`, files in `phonon` inside
//! the voice folder. One sentence per call. The British text rules of the app run first; its phonemes are not used.

use std::path::Path;
use std::time::Duration;

use ptts::checkpoint::Checkpoint;
use ptts::preprocess::{Lang, Normalize};
use ptts::synth::{SpeechOptions, Synth};

use crate::chunks::{self, Chunk, Sentence, Timed};
use crate::voice::RATE;
use crate::{numbers, words, years};

pub const FOLDER: &str = "phonon";
pub const FILES: [&str; 4] = ["config.json", "tokenizer.json", "model.safetensors", "voice.safetensors"];

pub struct Phonon {
    synth: Synth,
}

pub fn load(folder: &Path) -> Result<Phonon, String> {
    let dir = folder.join(FOLDER);
    for file in FILES.map(|name| dir.join(name)) {
        if !file.is_file() {
            return Err(format!("file not found: {}", file.display()));
        }
    }
    let checkpoint = Checkpoint::open(&dir).map_err(|e| e.to_string())?;
    let synth = checkpoint
        .builder(Normalize::for_lang(Lang::En))
        .add_voice("own", dir.join("voice.safetensors"))
        .voice("own")
        .build()
        .map_err(|e| e.to_string())?;
    if synth.sample_rate() as usize != RATE {
        return Err(format!("the Phonon model makes {} samples per second, not {RATE}", synth.sample_rate()));
    }
    Ok(Phonon { synth })
}

impl Phonon {
    /// The sound of sentence `from`.
    pub fn make(&mut self, list: &[Sentence], from: usize, speed: f32) -> Result<Chunk, String> {
        let Some(s) = list.get(from) else { return Err("no sentence to read".to_owned()) };
        self.call(list, from, s.from, speed)
    }

    /// The call for a click on byte `byte` of the block of sentence `from`: from the clicked word to the end of the sentence.
    pub fn jump(&mut self, list: &[Sentence], from: usize, byte: usize, speed: f32) -> Result<Chunk, String> {
        let Some(s) = list.get(from) else { return Err("no sentence to read".to_owned()) };
        let found = words::text_words(&s.whole[s.from..s.to]);
        let rel = byte.saturating_sub(s.from);
        let start = found.iter().find(|&&(_, b)| b > rel).or(found.last()).map_or(s.from, |&(a, _)| s.from + a);
        let mut chunk = self.call(list, from, start, speed)?;
        chunk.word = Some(byte);
        Ok(chunk)
    }

    /// `speed` is only noted in the chunk: the model takes its rate at load, which is not wired yet.
    fn call(&mut self, list: &[Sentence], from: usize, start: usize, speed: f32) -> Result<Chunk, String> {
        let s = list[from];
        let text = &s.whole[start..s.to];
        let paragraph_end = list.get(from + 1).is_none_or(|n| n.block != s.block);
        let mut pause = chunks::pause(&s.whole[s.from..s.to], paragraph_end, speed);
        let mut timed = Vec::new();
        let samples = if text.chars().any(char::is_alphanumeric) {
            let said = spoken(text);
            let mut stream = self.synth.stream_with(&said, &SpeechOptions::default().timings(true)).map_err(|e| e.to_string())?;
            let mut wave = Vec::new();
            for part in &mut stream {
                wave.extend(part.map_err(|e| e.to_string())?);
            }
            let (cut, gone) = chunks::trim(&wave);
            let samples = chunks::fade(cut);
            let offset = gone as f32 / RATE as f32;
            let seconds = samples.len() as f32 / RATE as f32;
            let old = words::text_words(text);
            let new = words::text_words(&said);
            let plain = |t: &str, list: &[(usize, usize)]| -> Vec<String> { list.iter().map(|&(a, b)| t[a..b].chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()).collect() };
            let back = sources(&plain(text, &old), &plain(&said, &new));
            let mut last = None;
            for t in stream.word_timings() {
                // the model counts characters, the text is cut by bytes
                let Some((byte, _)) = said.char_indices().nth(t.start) else { continue };
                let Some(&o) = new.iter().position(|&(_, b)| b > byte).and_then(|k| back.get(k)) else { continue };
                let Some(&(a, b)) = old.get(o) else { continue };
                // a word said as several is marked from the first of them
                if last.is_none_or(|l| o > l) {
                    last = Some(o);
                    timed.push(Timed { block: s.block, from: start + a, to: start + b, start: (t.from - offset).clamp(0.0, seconds) });
                }
            }
            samples
        } else {
            // only full stops: no sound, a pause like the end of a sentence
            pause += Duration::from_millis(160);
            Vec::new()
        };
        let marks = vec![samples.len() as f32 / RATE as f32];
        Ok(Chunk { from, end: from + 1, speed, word: None, marks, samples, words: timed, pause })
    }
}

/// The text as the model gets it: the user's respellings and the British rules. A `/phonemes/` rule is left out, Phonon takes none.
fn spoken(text: &str) -> String {
    let (text, _) = crate::pron::apply(text, |_| false);
    numbers::fix_times(&years::comma_after_intro(&years::fix_years(&numbers::fix_groups(&numbers::fix_ranges(&crate::british::fix(&crate::abbr::fix(&text)))))))
}

/// For each word of `new`, the word of `old` it comes from. Words found in both, in order, anchor it; what the rules rewrote
/// between two anchors is shared out over the words it replaced.
fn sources(old: &[String], new: &[String]) -> Vec<usize> {
    let (n, m) = (old.len(), new.len());
    if n == 0 {
        return vec![0; m];
    }
    let at = |i: usize, j: usize| i * (m + 1) + j;
    // longest common run of words from (i, j) on
    let mut best = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            best[at(i, j)] = if old[i] == new[j] { best[at(i + 1, j + 1)] + 1 } else { best[at(i + 1, j)].max(best[at(i, j + 1)]) };
        }
    }
    let share = |out: &mut Vec<usize>, i0: usize, i1: usize, count: usize| {
        for k in 0..count {
            // words added with nothing replaced go with the word before
            out.push(if i1 > i0 { i0 + k * (i1 - i0) / count } else { i0.saturating_sub(1).min(n - 1) });
        }
    };
    let mut out = Vec::with_capacity(m);
    let (mut i, mut j, mut i0, mut j0) = (0, 0, 0, 0);
    while i < n && j < m {
        if old[i] == new[j] {
            share(&mut out, i0, i, j - j0);
            out.push(i);
            i += 1;
            j += 1;
            (i0, j0) = (i, j);
        } else if best[at(i + 1, j)] >= best[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    share(&mut out, i0, n, m - j0);
    out
}
