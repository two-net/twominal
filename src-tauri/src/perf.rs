//! Measuring the performance targets (SRS §5.1) in the running app.
//!
//! Off unless the `TWOMINAL_PERF` environment variable names a file. Then the page, the
//! sessions and the main thread append what they measure to it as JSON lines, each stamped with
//! `t`, the milliseconds since the process started, for `tests/perf/measure.mjs` to read. When
//! it is off, every hook here returns at once.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::AppHandle;

use crate::platform;

/// How often running measurements are written out: often enough to tell one stretch of work,
/// such as printing a million lines, from what came before.
pub const PERIOD: Duration = Duration::from_millis(500);

struct Log {
    file: Mutex<File>,
    /// The process's start, in milliseconds since the Unix epoch.
    launched_ms: f64,
}

fn log() -> Option<&'static Log> {
    static LOG: OnceLock<Option<Log>> = OnceLock::new();
    LOG.get_or_init(|| {
        let path = std::env::var_os("TWOMINAL_PERF").filter(|path| !path.is_empty())?;
        // It names programs and tabs, so it is the user's alone, like the app's other files
        // (SEC-02).
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)
            .map_err(|err| eprintln!("The performance log couldn’t be opened: {err}"))
            .ok()?;
        let launched = platform::process_started().unwrap_or_else(SystemTime::now);
        Some(Log {
            file: Mutex::new(file),
            launched_ms: epoch_ms(launched),
        })
    })
    .as_ref()
}

fn epoch_ms(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64() * 1_000.0)
}

/// Whether measurements are being recorded.
pub fn enabled() -> bool {
    log().is_some()
}

/// Appends `entry`, an object with at least a `kind`, stamped with `t`: the milliseconds since
/// launch when it happened. An entry from the page says when in `at`, in milliseconds since the
/// Unix epoch, since it reaches here later; any other is stamped now.
pub fn record(mut entry: Value) {
    let Some(log) = log() else { return };
    let Some(object) = entry.as_object_mut() else {
        return;
    };
    let at = object
        .remove("at")
        .and_then(|at| at.as_f64())
        .unwrap_or_else(|| epoch_ms(SystemTime::now()));
    object.insert("t".into(), json!(round(at - log.launched_ms)));
    object.insert("pid".into(), json!(std::process::id()));
    let mut file = log
        .file
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = writeln!(file, "{entry}");
}

/// Notes that the app reached `name`, such as a step of starting up (PERF-01).
pub fn mark(name: &str) {
    if enabled() {
        record(json!({ "kind": "mark", "name": name }));
    }
}

/// Milliseconds to a hundredth, which is all the log needs.
pub fn round(ms: f64) -> f64 {
    (ms * 100.0).round() / 100.0
}

pub fn ms(duration: Duration) -> f64 {
    round(duration.as_secs_f64() * 1_000.0)
}

/// What the page measured.
#[tauri::command]
pub async fn perf_record(entries: Vec<Value>) {
    for entry in entries {
        record(entry);
    }
}

/// Measures how long work posted to the main thread waits there, where synchronous commands
/// such as typed input run: the longest wait in each period (PERF-03, PERF-05).
pub fn watch_main_thread(app: &AppHandle) {
    if !enabled() {
        return;
    }
    let app = app.clone();
    let longest = Arc::new(AtomicU64::new(0));
    let _ = std::thread::Builder::new()
        .name("perf-main-thread".into())
        .spawn(move || {
            let mut since = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(20));
                let posted = Instant::now();
                let longest_here = longest.clone();
                let ran = app.run_on_main_thread(move || {
                    let waited = posted.elapsed().as_micros() as u64;
                    longest_here.fetch_max(waited, Ordering::Relaxed);
                });
                if ran.is_err() {
                    return;
                }
                if since.elapsed() >= PERIOD {
                    let waited = longest.swap(0, Ordering::Relaxed);
                    record(json!({
                        "kind": "main-thread",
                        "maxWaitMs": round(waited as f64 / 1_000.0),
                        "periodMs": ms(since.elapsed()),
                    }));
                    since = Instant::now();
                }
            }
        });
}

/// A session worker's turns: each handles every message waiting and draws at most one frame, so
/// a keystroke waits at most one turn there (PERF-05). Records, for each period the session was
/// busy in, how many turns it took, the longest, and the frames drawn (PERF-08: none while
/// hidden).
pub struct Turns {
    session: u64,
    turns: u32,
    longest: Duration,
    frames: u32,
    since: Instant,
}

impl Turns {
    pub fn new(session: u64) -> Option<Self> {
        enabled().then(|| Self {
            session,
            turns: 0,
            longest: Duration::ZERO,
            frames: 0,
            since: Instant::now(),
        })
    }

    pub fn add(&mut self, took: Duration, framed: bool) {
        self.turns += 1;
        self.longest = self.longest.max(took);
        self.frames += u32::from(framed);
        if self.since.elapsed() >= PERIOD {
            // An idle session takes a turn a second, to look at its foreground process.
            if self.frames > 0 || self.turns > 2 || self.longest >= Duration::from_millis(1) {
                record(json!({
                    "kind": "worker",
                    "session": self.session,
                    "turns": self.turns,
                    "maxTurnMs": ms(self.longest),
                    "frames": self.frames,
                    "periodMs": ms(self.since.elapsed()),
                }));
            }
            self.turns = 0;
            self.longest = Duration::ZERO;
            self.frames = 0;
            self.since = Instant::now();
        }
    }
}

/// Timing for the performance tests, which run with
/// `cargo test --release -- --ignored perf_`.
#[cfg(test)]
pub mod bench {
    use std::fmt;
    use std::time::{Duration, Instant};

    /// The spread of some timings.
    #[derive(Clone, Copy, Debug)]
    pub struct Stats {
        pub runs: usize,
        pub p50: Duration,
        pub p95: Duration,
        pub max: Duration,
    }

    impl Stats {
        pub fn of(mut samples: Vec<Duration>) -> Self {
            assert!(!samples.is_empty());
            samples.sort();
            let at = |share: f64| {
                let index = ((samples.len() as f64 * share).ceil() as usize).max(1) - 1;
                samples[index.min(samples.len() - 1)]
            };
            Self {
                runs: samples.len(),
                p50: at(0.50),
                p95: at(0.95),
                max: *samples.last().unwrap(),
            }
        }
    }

    impl fmt::Display for Stats {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(
                f,
                "p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms over {} runs",
                self.p50.as_secs_f64() * 1e3,
                self.p95.as_secs_f64() * 1e3,
                self.max.as_secs_f64() * 1e3,
                self.runs
            )
        }
    }

    /// Times `work` `runs` times.
    pub fn time(runs: usize, mut work: impl FnMut()) -> Stats {
        let samples = (0..runs)
            .map(|_| {
                let started = Instant::now();
                work();
                started.elapsed()
            })
            .collect();
        Stats::of(samples)
    }

    /// Prints a timing so `--nocapture` shows it with its name.
    pub fn report(name: &str, stats: &Stats) {
        eprintln!("PERF {name}: {stats}");
    }

    /// Prints a single timing.
    pub fn report_once(name: &str, took: Duration) {
        eprintln!("PERF {name}: {:.2} ms", took.as_secs_f64() * 1e3);
    }

    #[test]
    fn percentiles_take_the_sample_at_or_above_the_share() {
        let samples = (1..=100).map(Duration::from_millis).collect();
        let stats = Stats::of(samples);
        assert_eq!(stats.p50, Duration::from_millis(50));
        assert_eq!(stats.p95, Duration::from_millis(95));
        assert_eq!(stats.max, Duration::from_millis(100));
        let one = Stats::of(vec![Duration::from_millis(7)]);
        assert_eq!((one.p50, one.p95), (one.max, one.max));
    }
}
