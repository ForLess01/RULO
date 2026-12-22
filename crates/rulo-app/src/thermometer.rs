//! Reads the system temperature away from the main thread: asking every sensor takes tens of
//! milliseconds, long enough to drop frames.

use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

pub struct Thermometer {
    latest: Arc<Mutex<Option<f32>>>,
    ask: SyncSender<()>,
}

impl Thermometer {
    /// Starts the reader thread, which takes a first reading right away.
    pub fn start(read: impl Fn() -> Option<f32> + Send + 'static) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let (ask, asked) = sync_channel(1);
        let slot = Arc::clone(&latest);
        let _ = std::thread::Builder::new()
            .name("rulo-thermometer".to_string())
            .spawn(move || {
                loop {
                    let reading = read();
                    if let Ok(mut latest) = slot.lock() {
                        *latest = reading;
                    }
                    if asked.recv().is_err() {
                        break;
                    }
                }
            });
        Self { latest, ask }
    }

    /// The last reading in degrees Celsius; also asks for a newer one. Never waits.
    pub fn poll(&self) -> Option<f32> {
        let _ = self.ask.try_send(());
        self.latest.lock().ok().and_then(|latest| *latest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn a_slow_sensor_never_holds_up_the_caller() {
        let readings = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&readings);
        let thermometer = Thermometer::start(move || {
            std::thread::sleep(Duration::from_millis(150));
            Some(40.0 + counter.fetch_add(1, Ordering::Relaxed) as f32)
        });
        let asked_at = Instant::now();
        assert_eq!(thermometer.poll(), None, "no reading yet");
        assert!(asked_at.elapsed() < Duration::from_millis(100));

        let deadline = Instant::now() + Duration::from_secs(10);
        while thermometer.poll() != Some(41.0) {
            assert!(Instant::now() < deadline, "no newer reading arrived");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
