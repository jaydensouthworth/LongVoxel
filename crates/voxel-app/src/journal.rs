//! A small side channel for the editor console. Standalone games still
//! use the normal stderr logger and allocate no history. Start collecting
//! on --edit (including startup) or when an editor is attached later.
use log::{Level, Log, Metadata, Record};
use std::{
    collections::VecDeque,
    fmt::{self, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

const CAPACITY: usize = 1024;
const MAX_BYTES: usize = 4096;
static LOG: OnceLock<Journal> = OnceLock::new();

#[derive(Clone)]
pub(crate) struct Entry {
    pub id: u64,
    pub at: Duration,
    pub level: Level,
    pub source: String,
    pub text: String,
    pub repeats: u64,
}

#[derive(Default)]
struct History {
    rows: VecDeque<Arc<Entry>>,
    next: u64,
}

impl History {
    fn push(&mut self, mut entry: Entry) {
        if let Some(last) = self.rows.back_mut() {
            if (last.level, &last.source, &last.text) == (entry.level, &entry.source, &entry.text) {
                let last = Arc::make_mut(last);
                last.repeats += 1;
                last.at = entry.at;
                return;
            }
        }
        if self.rows.len() == CAPACITY {
            self.rows.pop_front();
        }
        self.next += 1;
        entry.id = self.next;
        self.rows.push_back(Arc::new(entry));
    }
}

// A huge path, imported diagnostic or shader listing cannot monopolize
// the history. Formatting is outside the lock, even for custom Display.
#[derive(Default)]
struct Message(String);
impl Write for Message {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            if self.0.len() + c.len_utf8() + 3 > MAX_BYTES {
                self.0.push_str("...");
                return Err(fmt::Error);
            }
            self.0.push(if c.is_control() { ' ' } else { c });
        }
        Ok(())
    }
}
fn message(args: fmt::Arguments<'_>) -> String {
    let mut m = Message::default();
    let _ = m.write_fmt(args);
    m.0
}

pub(crate) struct Journal {
    start: Instant,
    revision: AtomicU64,
    history: Mutex<History>,
}
impl Default for Journal {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            revision: AtomicU64::new(1),
            history: Mutex::default(),
        }
    }
}
impl Journal {
    fn record(&self, record: &Record<'_>) {
        let mut entry = Entry {
            id: 0,
            at: Duration::ZERO,
            level: record.level(),
            source: message(format_args!("{}", record.target())),
            text: message(*record.args()),
            repeats: 1,
        };
        let mut h = self.history.lock().unwrap_or_else(|e| e.into_inner());
        entry.at = self.start.elapsed();
        h.push(entry);
        self.revision.fetch_add(1, Ordering::Release);
    }
    pub fn version(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
    pub fn clear(&self) {
        self.history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rows
            .clear();
        self.revision.fetch_add(1, Ordering::Release);
    }
    pub fn snapshot(&self) -> (u64, Vec<Arc<Entry>>) {
        let h = self.history.lock().unwrap_or_else(|e| e.into_inner());
        (self.version(), h.rows.iter().cloned().collect())
    }
}
pub(crate) fn attach() -> &'static Journal {
    LOG.get_or_init(Journal::default)
}

struct Tee(env_logger::Logger);
impl Log for Tee {
    fn enabled(&self, m: &Metadata<'_>) -> bool {
        self.0.enabled(m)
    }
    fn log(&self, r: &Record<'_>) {
        self.0.log(r);
        if let Some(journal) = LOG.get() {
            if self.0.matches(r) {
                journal.record(r);
            }
        }
    }
    fn flush(&self) {
        self.0.flush();
    }
}
pub(crate) fn init() {
    let logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).build();
    let filter = logger.filter();
    if std::env::args_os().any(|a| a == "--edit") {
        attach();
    }
    log::set_boxed_logger(Box::new(Tee(logger))).expect("logging already initialized");
    log::set_max_level(filter);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded_and_frozen_rows_stay_immutable() {
        let j = Journal::default();
        let add = |n: usize| {
            j.record(
                &Record::builder()
                    .level(Level::Warn)
                    .target("studio")
                    .args(format_args!("hello\n{n}"))
                    .build(),
            )
        };
        add(0);
        let (first, rows) = j.snapshot();
        add(0);
        assert!(j.version() > first);
        assert_eq!(rows[0].text, "hello 0");
        assert_eq!(rows[0].repeats, 1);
        assert_eq!(j.snapshot().1[0].repeats, 2);
        for i in 1..=CAPACITY + 1 {
            add(i);
        }
        let (_, rows) = j.snapshot();
        assert_eq!(rows.len(), CAPACITY);
        assert_eq!(rows[0].id, 3);
        j.clear();
        assert!(j.snapshot().1.is_empty());
        add(0);
        assert!(j.snapshot().1[0].id > rows.last().unwrap().id);
        let text = message(format_args!("a{}", "雪".repeat(MAX_BYTES)));
        assert!(text.len() <= MAX_BYTES && text.ends_with("..."));
    }
}
