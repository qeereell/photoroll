use std::{
    env,
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

static OUTPUT: OnceLock<Option<PathBuf>> = OnceLock::new();
static WRITE: Mutex<()> = Mutex::new(());

/// Records catalog phases only when an isolated benchmark requests a trace.
/// Buffer timed operations so trace I/O never runs inside their transactions.
pub struct CatalogTrace(Option<Trace>);

struct Trace {
    source: &'static str,
    epoch_ms: f64,
    started: Instant,
    spans: Vec<(&'static str, Instant, Instant)>,
}

impl CatalogTrace {
    pub fn new(source: &'static str) -> Self {
        Self(OUTPUT
            .get_or_init(|| env::var_os("PHOTO_ROLL_CATALOG_TRACE").map(PathBuf::from))
            .as_ref()
            .map(|_| Trace {
                source,
                epoch_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs_f64()
                    * 1000.0,
                started: Instant::now(),
                spans: Vec::new(),
            }))
    }

    pub fn now(&self) -> Option<Instant> {
        self.0.as_ref().map(|_| Instant::now())
    }

    pub fn record(&mut self, phase: &'static str, start: Option<Instant>) {
        if let (Some(trace), Some(start)) = (&mut self.0, start) {
            trace.spans.push((phase, start, Instant::now()));
        }
    }

    pub fn time<T>(&mut self, phase: &'static str, operation: impl FnOnce() -> T) -> T {
        let start = self.now();
        let result = operation();
        self.record(phase, start);
        result
    }
}

impl Drop for CatalogTrace {
    fn drop(&mut self) {
        let Some(trace) = self.0.take() else { return };
        if trace.spans.is_empty() { return; }
        let Some(path) = OUTPUT.get().and_then(Option::as_ref) else { return };
        let Ok(_lock) = WRITE.lock() else { return };
        let Ok(file) = OpenOptions::new().append(true).create(true).open(path) else { return };
        let mut file = BufWriter::new(file);
        for (phase, start, end) in trace.spans {
            let at = trace.epoch_ms + start.duration_since(trace.started).as_secs_f64() * 1000.0;
            let duration = end.duration_since(start).as_secs_f64() * 1000.0;
            let _ = writeln!(file, "{}\t{}\t{at:.4}\t{duration:.4}\t{:.4}", trace.source, phase, trace.epoch_ms);
        }
    }
}
