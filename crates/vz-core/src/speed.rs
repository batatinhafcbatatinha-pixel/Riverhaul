//! Medição de velocidade e previsões de tempo.

use std::time::Duration;

/// Média móvel exponencial ponderada pelo tempo, com variância, para mostrar
/// uma velocidade estável e uma faixa de confiança honesta.
#[derive(Clone, Debug)]
pub struct SpeedMeter {
    /// Constante de tempo: quanto menor, mais rápido reage.
    tau: f64,
    mean: f64,
    var: f64,
    primed: bool,
}

impl Default for SpeedMeter {
    fn default() -> Self {
        Self::new(Duration::from_secs(4))
    }
}

impl SpeedMeter {
    pub fn new(tau: Duration) -> Self {
        Self {
            tau: tau.as_secs_f64().max(0.001),
            mean: 0.0,
            var: 0.0,
            primed: false,
        }
    }

    /// Registra `bytes` recebidos num intervalo `dt`.
    pub fn update(&mut self, bytes: u64, dt: Duration) {
        let dt_s = dt.as_secs_f64();
        if dt_s <= 0.0 {
            return;
        }
        let sample = bytes as f64 / dt_s;
        if !self.primed {
            self.mean = sample;
            self.var = 0.0;
            self.primed = true;
            return;
        }
        let a = 1.0 - (-dt_s / self.tau).exp();
        let diff = sample - self.mean;
        self.mean += a * diff;
        self.var = (1.0 - a) * (self.var + a * diff * diff);
    }

    /// Velocidade suavizada em bytes/s.
    pub fn speed(&self) -> f64 {
        self.mean
    }

    pub fn stddev(&self) -> f64 {
        self.var.sqrt()
    }

    /// Faixa de tempo restante (otimista, pessimista).
    ///
    /// Se a velocidade varia pouco (< 15%), os dois valores são iguais e a UI
    /// mostra um número só; senão mostra "entre X e Y".
    pub fn eta_range(&self, remaining: u64) -> Option<(Duration, Duration)> {
        if !self.primed || self.mean <= 0.0 {
            return None;
        }
        let sd = self.stddev();
        let secs = |bps: f64| Duration::from_secs_f64(remaining as f64 / bps);
        if sd / self.mean < 0.15 {
            let d = secs(self.mean);
            return Some((d, d));
        }
        let fast = self.mean + sd / 2.0;
        let slow = (self.mean - sd / 2.0).max(self.mean * 0.25);
        Some((secs(fast), secs(slow)))
    }
}

/// Mediana — usada para o "chute" de velocidade pelo histórico de um host.
pub fn median(values: &[f64]) -> Option<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let m = v.len() / 2;
    Some(if v.len().is_multiple_of(2) {
        (v[m - 1] + v[m]) / 2.0
    } else {
        v[m]
    })
}

/// Simula a fila e devolve, para cada item (na ordem dada), quanto tempo a
/// partir de agora até ele terminar.
///
/// Modelo: até `slots` itens baixam ao mesmo tempo dividindo a banda
/// `total_bps` igualmente, cada um limitado a `per_item_bps` (limite do host
/// ou do servidor). Quando um termina, o próximo da fila entra.
pub fn simulate_queue(
    remaining: &[u64],
    slots: usize,
    total_bps: f64,
    per_item_bps: Option<f64>,
) -> Option<Vec<Duration>> {
    // `is_nan` cobre NaN, que não é maior nem menor que zero.
    if slots == 0 || total_bps.is_nan() || total_bps <= 0.0 {
        return None;
    }
    let cap = per_item_bps.filter(|c| *c > 0.0).unwrap_or(f64::INFINITY);
    let mut left: Vec<f64> = remaining.iter().map(|&b| b as f64).collect();
    let mut done = vec![Duration::ZERO; left.len()];
    let mut active: Vec<usize> = Vec::new();
    let mut next = 0;
    let mut now = 0.0_f64;

    loop {
        while active.len() < slots && next < left.len() {
            active.push(next);
            next += 1;
        }
        if active.is_empty() {
            break;
        }
        let rate = (total_bps / active.len() as f64).min(cap);
        let step = active
            .iter()
            .map(|&i| left[i] / rate)
            .fold(f64::INFINITY, f64::min);
        now += step;
        active.retain(|&i| {
            left[i] -= rate * step;
            if left[i] <= 1e-6 {
                done[i] = Duration::from_secs_f64(now);
                false
            } else {
                true
            }
        });
    }
    Some(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn steady_speed_converges_and_has_single_eta() {
        let mut m = SpeedMeter::default();
        for _ in 0..50 {
            m.update(1_000_000, S);
        }
        assert!((m.speed() - 1e6).abs() < 1.0);
        let (a, b) = m.eta_range(10_000_000).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.as_secs(), 10);
    }

    #[test]
    fn jittery_speed_gives_range() {
        let mut m = SpeedMeter::default();
        for i in 0..60 {
            m.update(if i % 2 == 0 { 200_000 } else { 1_800_000 }, S);
        }
        let (fast, slow) = m.eta_range(10_000_000).unwrap();
        assert!(fast < slow, "{fast:?} {slow:?}");
    }

    #[test]
    fn no_data_no_eta() {
        assert!(SpeedMeter::default().eta_range(10).is_none());
    }

    #[test]
    fn medians() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), Some(2.5));
    }

    fn secs(v: &[Duration]) -> Vec<f64> {
        v.iter()
            .map(|d| (d.as_secs_f64() * 100.0).round() / 100.0)
            .collect()
    }

    #[test]
    fn queue_one_slot_is_sequential() {
        let r = simulate_queue(&[100, 200, 50], 1, 100.0, None).unwrap();
        assert_eq!(secs(&r), [1.0, 3.0, 3.5]);
    }

    #[test]
    fn queue_shares_bandwidth() {
        // 2 vagas, 100 B/s: cada um a 50 B/s; o de 100 B termina em 2s,
        // aí o de 300 B (que já tinha 100) segue sozinho a 100 B/s: +2s.
        let r = simulate_queue(&[100, 300], 2, 100.0, None).unwrap();
        assert_eq!(secs(&r), [2.0, 4.0]);
    }

    #[test]
    fn queue_respects_per_item_cap() {
        // Banda sobrando, mas cada item limitado a 10 B/s.
        let r = simulate_queue(&[100, 100], 2, 1000.0, Some(10.0)).unwrap();
        assert_eq!(secs(&r), [10.0, 10.0]);
    }

    #[test]
    fn queue_invalid_inputs() {
        assert!(simulate_queue(&[1], 0, 10.0, None).is_none());
        assert!(simulate_queue(&[1], 1, 0.0, None).is_none());
        assert_eq!(
            simulate_queue(&[], 2, 10.0, None).unwrap(),
            Vec::<Duration>::new()
        );
    }
}
