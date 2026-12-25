//! Zero-overhead startup & model-load profiler activated only when `P2L_PROFILE` env var is set.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct Profiler {
    start: Instant,
    log_path: String,
    lines: Mutex<Vec<String>>,
}

static PROFILER: OnceLock<Option<Profiler>> = OnceLock::new();

pub fn init() {
    let _ = PROFILER.get_or_init(|| {
        std::env::var("P2L_PROFILE")
            .ok()
            .filter(|s| !s.is_empty())
            .map(|log_path| Profiler {
                start: Instant::now(),
                log_path,
                lines: Mutex::new(Vec::with_capacity(32)),
            })
    });
}

#[inline]
pub fn enabled() -> bool {
    PROFILER.get().is_some_and(|p| p.is_some())
}

#[inline]
pub fn mark(label: &str) {
    let Some(Some(p)) = PROFILER.get() else { return };
    let ms = p.start.elapsed().as_secs_f64() * 1000.0;
    if let Ok(mut lines) = p.lines.lock() {
        lines.push(format!("{ms:7.2} ms  {label}"));
    }
}

#[inline]
pub fn span_ms(label: &str, since: Instant) {
    let Some(Some(p)) = PROFILER.get() else { return };
    let at = p.start.elapsed().as_secs_f64() * 1000.0;
    let dur = since.elapsed().as_secs_f64() * 1000.0;
    if let Ok(mut lines) = p.lines.lock() {
        lines.push(format!("{at:7.2} ms  {label} ({dur:.2} ms)"));
    }
}

pub fn flush() {
    let Some(Some(p)) = PROFILER.get() else { return };
    if let Ok(lines) = p.lines.lock() {
        let _ = std::fs::write(&p.log_path, lines.join("\n") + "\n");
    }
}
