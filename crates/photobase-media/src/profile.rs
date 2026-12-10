//! Local phase timings for diagnostic builds only. Never enabled in distribution by default.
#[cfg(feature = "media-profile")]
pub struct Timer {
    id: i64,
    phase: &'static str,
    start: std::time::Instant,
    spans: Vec<(&'static str, u128)>,
    outcome: &'static str,
    scope: Option<&'static str>,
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
            scope: None,
        }
    }
    pub fn analysis(id: i64, scope: &'static str) -> Self {
        let mut timer = Self::new(id);
        timer.scope = Some(scope);
        timer
    }
    pub fn silent() -> Self {
        Self::new(-1)
    }
    pub fn stack(id: i64) -> Self {
        let mut timer = Self::new(id);
        timer.phase = "stack_catalog_sql";
        timer.outcome = "stack";
        timer
    }
    pub fn begin(&mut self, phase: &'static str) {
        self.spans
            .push((self.phase, self.start.elapsed().as_micros()));
        self.phase = phase;
        self.start = std::time::Instant::now();
    }
    pub fn io(&mut self, phase: &'static str, micros: u128) {
        self.spans.push((phase, micros));
    }
    pub fn success(&mut self, cached: bool) {
        self.outcome = if cached { "cached" } else { "generated" };
    }
}
#[cfg(feature = "media-profile")]
impl Drop for Timer {
    fn drop(&mut self) {
        use std::io::Write;
        if self.id < 0 {
            return;
        }
        self.spans
            .push((self.phase, self.start.elapsed().as_micros()));
        let variable = if self.scope.is_some() {
            "PHOTO_ROLL_ANALYSIS_PROFILE"
        } else {
            "PHOTO_ROLL_MEDIA_PROFILE"
        };
        if let Some(path) = std::env::var_os(variable) {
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
                if let Some(scope) = self.scope {
                    let _ = writeln!(file, "{}\t{}\t{}\t{}", self.id, self.outcome, scope, phases);
                } else {
                    let _ = writeln!(file, "{}\t{}\t{}", self.id, self.outcome, phases);
                }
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
    pub fn analysis(_: i64, _: &'static str) -> Self {
        Self
    }
    pub fn silent() -> Self {
        Self
    }
    pub fn stack(_: i64) -> Self {
        Self
    }
    pub fn begin(&mut self, _: &'static str) {}
    pub fn io(&mut self, _: &'static str, _: u128) {}
    pub fn success(&mut self, _: bool) {}
}

/// Measures calls to the underlying file, below the reader or writer buffer.
pub struct FileIo<'a, T> {
    inner: T,
    micros: &'a mut u128,
}
pub fn file_io<T>(inner: T, micros: &mut u128) -> FileIo<'_, T> {
    FileIo { inner, micros }
}
impl<T> FileIo<'_, T> {
    pub fn micros(&self) -> u128 {
        *self.micros
    }
    #[inline]
    fn measure<U>(&mut self, op: impl FnOnce(&mut T) -> U) -> U {
        #[cfg(feature = "media-profile")]
        let start = std::time::Instant::now();
        let value = op(&mut self.inner);
        #[cfg(feature = "media-profile")]
        {
            *self.micros += start.elapsed().as_micros();
        }
        let _ = &self.micros;
        value
    }
}
impl<T: std::io::Read> std::io::Read for FileIo<'_, T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.measure(|inner| inner.read(buf))
    }
}
impl<T: std::io::Write> std::io::Write for FileIo<'_, T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.measure(|inner| inner.write(buf))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.measure(std::io::Write::flush)
    }
}
impl<T: std::io::Seek> std::io::Seek for FileIo<'_, T> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.measure(|inner| inner.seek(pos))
    }
}
