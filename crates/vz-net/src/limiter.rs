//! Limite de velocidade (token bucket), compartilhável entre downloads.
//!
//! O limite pode mudar a qualquer momento (`set_rate`), inclusive para
//! "sem limite" (0). Quem pede mais bytes do que há no balde fica devendo e
//! dorme o tempo da dívida, o que mantém a média exata sem picos.

use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct RateLimiter {
    inner: Mutex<State>,
}

#[derive(Debug)]
struct State {
    /// bytes/s; 0 = sem limite.
    rate: u64,
    tokens: f64,
    last: Instant,
}

impl RateLimiter {
    pub fn new(rate: Option<u64>) -> Self {
        Self {
            inner: Mutex::new(State {
                rate: rate.unwrap_or(0),
                tokens: 0.0,
                last: Instant::now(),
            }),
        }
    }

    pub fn unlimited() -> Self {
        Self::new(None)
    }

    pub fn set_rate(&self, rate: Option<u64>) {
        let mut s = self.inner.lock().unwrap();
        s.rate = rate.unwrap_or(0);
        s.tokens = s.tokens.min(s.rate as f64);
        s.last = Instant::now();
    }

    pub fn rate(&self) -> Option<u64> {
        let r = self.inner.lock().unwrap().rate;
        (r > 0).then_some(r)
    }

    /// Quanto esperar para consumir `n` bytes (e já os consome).
    fn take(&self, n: usize) -> Duration {
        let mut s = self.inner.lock().unwrap();
        if s.rate == 0 {
            return Duration::ZERO;
        }
        let now = Instant::now();
        let rate = s.rate as f64;
        // Balde de no máximo 1/4 s de rajada.
        s.tokens = (s.tokens + now.duration_since(s.last).as_secs_f64() * rate).min(rate / 4.0);
        s.last = now;
        s.tokens -= n as f64;
        if s.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(-s.tokens / rate)
        }
    }

    pub async fn acquire(&self, n: usize) {
        let wait = self.take(n);
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_never_waits() {
        let l = RateLimiter::unlimited();
        assert_eq!(l.take(usize::MAX / 2), Duration::ZERO);
        assert_eq!(l.rate(), None);
    }

    #[tokio::test]
    async fn limit_enforces_average() {
        let l = RateLimiter::new(Some(1_000_000));
        let t = Instant::now();
        for _ in 0..10 {
            l.acquire(50_000).await; // 500 KB a 1 MB/s ≈ 0,5 s
        }
        let el = t.elapsed();
        assert!(el >= Duration::from_millis(400), "{el:?}");
        assert!(el < Duration::from_millis(900), "{el:?}");
    }

    #[test]
    fn rate_change_and_zero_means_unlimited() {
        let l = RateLimiter::new(Some(10));
        l.set_rate(Some(0));
        assert_eq!(l.rate(), None);
        assert_eq!(l.take(1_000), Duration::ZERO);
    }
}
