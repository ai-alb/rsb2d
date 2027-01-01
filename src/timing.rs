//! How long the last reading took to its first sound (`Settings` shows it). Kept in memory only.

use std::cell::Cell;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What the model's runs took.
#[derive(Clone, Copy, Default)]
pub struct Cost {
    model: Duration,
    /// Seconds of sound the runs made.
    audio: f32,
    runs: u32,
}

impl Cost {
    fn add(&mut self, other: Cost) {
        self.model += other.model;
        self.audio += other.audio;
        self.runs += other.runs;
    }
}

thread_local! {
    // per thread: the pipe and the spoken controls run the model too, on their own threads
    static RUNS: Cell<Cost> = Cell::default();
}

/// One run of the model on this thread.
pub fn ran(model: Duration, audio: f32) {
    RUNS.with(|runs| {
        let mut sum = runs.get();
        sum.add(Cost { model, audio, runs: 1 });
        runs.set(sum);
    });
}

/// The runs of this thread since the last `take`.
pub fn take() -> Cost {
    RUNS.with(Cell::take)
}

static LAST: Mutex<Option<String>> = Mutex::new(None);

/// A start or a click that has not been heard yet.
pub struct Wait {
    since: Instant,
    load: Duration,
    cost: Cost,
}

impl Wait {
    pub fn new(since: Instant, load: Duration) -> Wait {
        Wait { since, load, cost: Cost::default() }
    }

    pub fn add(&mut self, cost: Cost) {
        self.cost.add(cost);
    }

    /// The first sound has begun: what it took is kept for `last`.
    pub fn heard(self) {
        let mut line = format!("Last start: {:.2} s to first sound, loading {:.2} s", self.since.elapsed().as_secs_f32(), self.load.as_secs_f32());
        let model = self.cost.model.as_secs_f32();
        // Phonon's runs are not counted
        if self.cost.runs > 0 && model > 0.0 {
            line += &format!(", model {model:.2} s (runs: {}, {:.1}x real time)", self.cost.runs, self.cost.audio / model);
        }
        line.push('.');
        *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(line);
    }
}

pub fn last() -> Option<String> {
    LAST.lock().unwrap_or_else(PoisonError::into_inner).clone()
}
