// WO0092 diagnostic provenance tracing. Behavior-neutral; gated by
// XWS_TRACE_PROVENANCE=1. Logs at target "provenance".

use std::fmt::Arguments;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static SEQ: AtomicU64 = AtomicU64::new(0);
static RUN: OnceLock<String> = OnceLock::new();
static ON: OnceLock<bool> = OnceLock::new();

pub fn enabled() -> bool {
    *ON.get_or_init(|| {
        std::env::var("XWS_TRACE_PROVENANCE")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false)
    })
}

fn run_id() -> &'static str {
    RUN.get_or_init(|| {
        std::env::var("XWS_TRACE_RUN").unwrap_or_else(|_| "default".to_string())
    })
}

pub fn event(name: &str, args: Arguments<'_>) {
    if !enabled() {
        return;
    }
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let ms = START.get_or_init(Instant::now).elapsed().as_millis();
    log::info!(
        target: "provenance",
        "seq={} t_ms={} run={} event={} {}",
        seq,
        ms,
        run_id(),
        name,
        args
    );
}

pub fn digest(bytes: &[u8]) -> u64 {
    let mut h = 1469598103934665603u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(1099511628211);
    }
    h
}

pub fn sample_bgra(bytes: &[u8], width: u16, height: u16, x: u16, y: u16) -> u32 {
    if x >= width || y >= height {
        return 0;
    }
    let off = (y as usize * width as usize + x as usize) * 4;
    if off + 4 > bytes.len() {
        return 0;
    }
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

#[macro_export]
macro_rules! prov {
    ($name:expr, $($arg:tt)*) => {
        $crate::server::trace::event($name, format_args!($($arg)*))
    };
}
