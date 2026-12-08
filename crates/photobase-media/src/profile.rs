//! Local phase timings for diagnostic builds only. Never enabled in distribution by default.
#[cfg(feature = "media-profile")]
pub struct Timer {
    id: i64,
    phase: &'static str,
    start: std::time::Instant,
    spans: Vec<(&'static str, u128)>,
    outcome: &'static str,
}
#[cfg(feature = "media-profile")]
impl Timer {
    pub fn new(id: i64) -> Self {
        Self {
            id,
            phase: "catalog_stat",
            start: std::time::Instant::now(),
            spans: Vec::with_capacity(6),
            outcome: "error",
        }
    }
    pub fn begin(&mut self, phase: &'static str) {
        self.spans
            .push((self.phase, self.start.elapsed().as_micros()));
        self.phase = phase;
        self.start = std::time::Instant::now();
    }
    pub fn success(&mut self, cached: bool) {
        self.outcome = if cached { "cached" } else { "generated" };
    }
}
#[cfg(feature = "media-profile")]
impl Drop for Timer {
    fn drop(&mut self) {
        use std::io::Write;
        self.spans
            .push((self.phase, self.start.elapsed().as_micros()));
        if let Some(path) = std::env::var_os("PHOTO_ROLL_MEDIA_PROFILE") {
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let phases = self
                    .spans
                    .iter()
                    .map(|(p, us)| format!("{p}={us}"))
                    .collect::<Vec<_>>()
                    .join("\t");
                let _ = writeln!(file, "{}\t{}\t{}", self.id, self.outcome, phases);
            }
        }
    }
}
#[cfg(not(feature = "media-profile"))]
pub struct Timer;
#[cfg(not(feature = "media-profile"))]
impl Timer {
    pub fn new(_: i64) -> Self {
        Self
    }
    pub fn begin(&mut self, _: &'static str) {}
    pub fn success(&mut self, _: bool) {}
}
