use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

struct LimiterState {
    tokens: f64,
    last_refill: Instant,
}

#[derive(Clone)]
pub struct RateLimiter {
    limit_bps: Option<u64>,
    state: Arc<Mutex<LimiterState>>,
}

impl RateLimiter {
    pub fn new(limit_bps: Option<u64>) -> Self {
        Self {
            limit_bps: limit_bps.filter(|&v| v > 0),
            state: Arc::new(Mutex::new(LimiterState {
                tokens: 0.0,
                last_refill: Instant::now(),
            })),
        }
    }

    pub fn is_limited(&self) -> bool {
        self.limit_bps.is_some()
    }

    pub async fn acquire(&self, bytes: usize) {
        let Some(limit) = self.limit_bps else {
            return;
        };
        if bytes == 0 {
            return;
        }

        let rate = limit as f64;
        let capacity = rate.max(bytes as f64);
        let needed = bytes as f64;

        loop {
            let wait_dur = {
                let mut st = self.state.lock().await;
                let now = Instant::now();
                let elapsed = now.duration_since(st.last_refill).as_secs_f64();
                st.last_refill = now;
                st.tokens = (st.tokens + elapsed * rate).min(capacity);

                if st.tokens >= needed {
                    st.tokens -= needed;
                    return;
                }
                let deficit = needed - st.tokens;
                Duration::from_secs_f64((deficit / rate).max(0.001))
            };
            tokio::time::sleep(wait_dur).await;
        }
    }
}
