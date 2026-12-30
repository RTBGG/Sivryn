//! Local presentation counters. Sampling does not schedule frames.
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

pub static ADAPTER: OnceLock<String> = OnceLock::new();
static COUNTERS: Mutex<Counters> = Mutex::new(Counters {
    presents: 0,
    last: None,
    longest: Duration::ZERO,
    render: Duration::ZERO,
    renders: 0,
});

struct Counters {
    presents: u64,
    last: Option<Instant>,
    longest: Duration,
    render: Duration,
    renders: u64,
}

pub(crate) fn present() {
    if let Ok(mut c) = COUNTERS.lock() {
        let now = Instant::now();
        c.presents += 1;
        if let Some(last) = c.last.replace(now) {
            let dt = now.duration_since(last);
            if dt < Duration::from_millis(250) {
                c.longest = c.longest.max(dt);
            }
        }
    }
}

pub fn rendered(elapsed: Duration) {
    if let Ok(mut c) = COUNTERS.lock() {
        c.render += elapsed;
        c.renders += 1;
    }
}

/// Presented frames, maximum active gap and mean render time since last sample.
pub fn sample() -> (u64, Duration, Duration) {
    let mut c = COUNTERS.lock().unwrap_or_else(|e| e.into_inner());
    let result = (c.presents, c.longest, c.render.div_f64(c.renders.max(1) as f64));
    c.presents = 0;
    c.longest = Duration::ZERO;
    c.render = Duration::ZERO;
    c.renders = 0;
    result
}
