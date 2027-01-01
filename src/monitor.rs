//! The UI only consumes the most recent sample. A change of physical devices
//! gets a fresh mailbox, so even a slow driver cannot mix the old and new cards.
use crate::{
    engine::GpuInfo,
    telemetry::{Reading, Sampler},
};
use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(1);
const EXPIRES: Duration = Duration::from_secs(4);

type Sample = (Instant, Vec<Reading>);

struct Feed {
    ids: Vec<String>,
    latest: Arc<Mutex<Option<Sample>>>,
    // Dropping the sender wakes the worker even during its idle interval.
    _stop: mpsc::Sender<()>,
}

impl Feed {
    fn start(cards: &[GpuInfo]) -> Self {
        let ids: Vec<_> = cards.iter().map(|g| g.uuid.clone()).collect();
        let latest = Arc::new(Mutex::new(None));
        let (stop, stopped) = mpsc::channel();
        let inbox = Arc::clone(&latest);
        let sources = ids.clone();
        thread::spawn(move || {
            let mut sampler = Sampler::new();
            loop {
                let start = Instant::now();
                let data = sampler.sample(&sources);
                *inbox.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), data));
                let delay = INTERVAL
                    .saturating_sub(start.elapsed())
                    .max(Duration::from_millis(100));
                if !matches!(
                    stopped.recv_timeout(delay),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self {
            ids,
            latest,
            _stop: stop,
        }
    }
}

#[derive(Default)]
pub struct Monitor {
    feed: Option<Feed>,
    sample: Option<Sample>,
}

impl Monitor {
    pub fn readings(&self) -> &[Reading] {
        self.sample.as_ref().map_or(&[], |(_, readings)| readings)
    }

    pub fn update(&mut self, cards: &[GpuInfo]) -> bool {
        if cards.is_empty() {
            self.feed = None;
            return self.sample.take().is_some();
        }
        if !self
            .feed
            .as_ref()
            .is_some_and(|feed| feed.ids.iter().eq(cards.iter().map(|gpu| &gpu.uuid)))
        {
            self.sample = None;
            self.feed = Some(Feed::start(cards));
            return true;
        }
        let next = self
            .feed
            .as_ref()
            .and_then(|feed| feed.latest.try_lock().ok()?.take());
        self.apply(next)
    }

    fn apply(&mut self, next: Option<Sample>) -> bool {
        if let Some((time, data)) = next.filter(|(time, _)| time.elapsed() < EXPIRES) {
            let changed = self.readings() != data;
            self.sample = Some((time, data));
            return changed;
        }
        if self
            .sample
            .as_ref()
            .is_some_and(|(time, _)| time.elapsed() >= EXPIRES)
        {
            self.sample = None;
            return true;
        }
        false
    }
}

#[test]
#[ignore = "requires two NVIDIA cards"]
fn live_monitor_repeats_and_switches_cards() {
    let cards = crate::engine::list_gpus();
    assert!(cards.len() >= 2);
    let mut monitor = Monitor::default();
    for selected in [&cards[..2], &cards[1..2], &cards[..1]] {
        assert!(monitor.update(selected));
        assert!(monitor.readings().is_empty());
        let start = Instant::now();
        let mut first = None;
        loop {
            thread::sleep(Duration::from_millis(25));
            monitor.update(selected);
            assert!(start.elapsed() < Duration::from_secs(8));
            if let Some((when, entries)) = &monitor.sample {
                assert!(entries
                    .iter()
                    .map(|r| &r.uuid)
                    .eq(selected.iter().map(|c| &c.uuid)));
                assert!(entries
                    .iter()
                    .all(|r| r.usage.is_some() && r.used_mib.is_some() && r.total_mib.is_some()));
                if let Some(prev) = first {
                    if *when != prev {
                        eprintln!(
                            "{} cards, sample interval {:?}",
                            selected.len(),
                            when.duration_since(prev)
                        );
                        break;
                    }
                } else {
                    first = Some(*when);
                }
            }
        }
    }
    assert!(monitor.update(&[]));
    assert!(monitor.feed.is_none() && monitor.readings().is_empty());
}

#[test]
fn stale_samples_disappear_and_equal_values_skip_repainting() {
    let mut monitor = Monitor::default();
    let sample = vec![Reading {
        uuid: "GPU-a".into(),
        usage: Some(0),
        ..Default::default()
    }];
    assert!(monitor.apply(Some((Instant::now(), sample.clone()))));
    assert!(!monitor.apply(Some((Instant::now(), sample.clone()))));
    monitor.sample.as_mut().unwrap().0 = Instant::now() - EXPIRES;
    assert!(monitor.apply(None));
    assert!(monitor.readings().is_empty());
    assert!(!monitor.apply(Some((Instant::now() - EXPIRES, sample.clone()))));
    monitor.apply(Some((Instant::now(), sample)));
    assert!(monitor.update(&[]));
    assert!(monitor.readings().is_empty());
}
