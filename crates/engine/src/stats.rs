//! In-process counters for the engine health view: checks stored and their database write time over
//! the last minute, in one bucket per second.
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

struct Bucket {
    sec: AtomicI64,
    beats: AtomicU64,
    micros: AtomicU64,
}

static BUCKETS: [Bucket; 60] = [const {
    Bucket {
        sec: AtomicI64::new(0),
        beats: AtomicU64::new(0),
        micros: AtomicU64::new(0),
    }
}; 60];

/// One stored beat and how long its write took.
/// shortcut: a bucket reused for a new second is reset without a lock, so a beat recorded at that
/// exact moment can be lost; fine for a health gauge.
pub(crate) fn record_store(elapsed: Duration) {
    let now = chrono::Utc::now().timestamp();
    let b = &BUCKETS[now.rem_euclid(60) as usize];
    if b.sec.swap(now, Relaxed) != now {
        b.beats.store(0, Relaxed);
        b.micros.store(0, Relaxed);
    }
    b.beats.fetch_add(1, Relaxed);
    b.micros.fetch_add(
        u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX),
        Relaxed,
    );
}

/// Checks stored in the last 60 s and their average write time in ms (`None` without checks).
pub fn last_minute() -> (u64, Option<f64>) {
    let now = chrono::Utc::now().timestamp();
    let (mut beats, mut micros) = (0u64, 0u64);
    for b in &BUCKETS {
        if now - b.sec.load(Relaxed) < 60 {
            beats += b.beats.load(Relaxed);
            micros += b.micros.load(Relaxed);
        }
    }
    let avg = (beats > 0).then(|| micros as f64 / beats as f64 / 1000.0);
    (beats, avg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_recent_writes() {
        let (before, _) = last_minute();
        record_store(Duration::from_millis(4));
        record_store(Duration::from_millis(6));
        let (after, avg) = last_minute();
        assert!(after >= before + 2);
        assert!(avg.is_some_and(|ms| ms > 0.0));
    }
}
