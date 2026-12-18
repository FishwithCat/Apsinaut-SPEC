//! Monotonic milestones from entry to main. Only enabled for --timeline.
use std::{sync::OnceLock, time::Instant};
static START: OnceLock<Instant> = OnceLock::new();

pub fn start(now: Instant) {
    if START.set(now).is_err() {
        return;
    }
    eprintln!("startup_ms,stage");
    eprintln!("0,main");
    mark("arguments");
}
pub fn mark(stage: &str) {
    if let Some(t) = START.get() {
        eprintln!("{:.3},{stage}", t.elapsed().as_secs_f64() * 1000.);
    }
}

pub fn first_present() {
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| mark("first_present"));
}

pub fn hitch(dt: f64, [simulation, draw]: [f64; 2]) {
    if let Some(t) = START.get() {
        eprintln!(
            "hitch at_ms={:.3} interval_ms={:.3} simulation_ms={:.3} draw_present_ms={:.3} other_ms={:.3}",
            t.elapsed().as_secs_f64() * 1000.,
            dt * 1000.,
            simulation * 1000.,
            draw * 1000.,
            (dt - simulation - draw) * 1000.
        );
    }
}
