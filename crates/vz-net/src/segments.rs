//! Tabela de segmentos de um download.
//!
//! Cada segmento é um trecho `[start, end)` do arquivo, baixado por no máximo
//! uma conexão. `next` é até onde a conexão já *reservou* (dados em trânsito
//! ou no buffer) e `done` até onde já foi *gravado em disco*.
//! Invariante: `start <= done <= next <= end`.
//!
//! Divisão dinâmica: quando sobra conexão, o segmento com mais bytes ainda
//! não reservados é cortado ao meio; a conexão dona continua até o novo `end`
//! e uma conexão nova assume a metade final. Assim o fim do download não fica
//! preso numa única conexão lenta.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seg {
    pub start: u64,
    pub done: u64,
    pub end: u64,
    #[serde(skip)]
    pub next: u64,
    #[serde(skip)]
    pub busy: bool,
}

impl Seg {
    fn new(start: u64, end: u64) -> Self {
        Self {
            start,
            done: start,
            end,
            next: start,
            busy: false,
        }
    }

    /// Bytes ainda não reservados por ninguém.
    fn unclaimed(&self) -> u64 {
        self.end - self.next
    }

    fn complete(&self) -> bool {
        self.done >= self.end
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    size: u64,
    segs: Vec<Seg>,
}

impl Table {
    pub fn new(size: u64) -> Self {
        Self {
            size,
            segs: vec![Seg::new(0, size)],
        }
    }

    /// Reconstrói a partir do estado salvo. Devolve `None` se o estado não
    /// faz sentido para esse tamanho (aí o download recomeça).
    pub fn from_saved(size: u64, saved: Vec<Seg>) -> Option<Self> {
        let mut segs: Vec<Seg> = saved
            .into_iter()
            .map(|s| Seg {
                next: s.done,
                busy: false,
                ..s
            })
            .collect();
        segs.sort_by_key(|s| s.start);
        let mut expect = 0;
        for s in &segs {
            if s.start != expect || s.done < s.start || s.done > s.end {
                return None;
            }
            expect = s.end;
        }
        (expect == size && !segs.is_empty()).then_some(Self { size, segs })
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn segments(&self) -> &[Seg] {
        &self.segs
    }

    /// Bytes gravados em disco.
    pub fn done_bytes(&self) -> u64 {
        self.segs.iter().map(|s| s.done - s.start).sum()
    }

    pub fn is_complete(&self) -> bool {
        self.segs.iter().all(Seg::complete)
    }

    pub fn busy_count(&self) -> usize {
        self.segs.iter().filter(|s| s.busy).count()
    }

    /// Pega um segmento incompleto que esteja sem conexão.
    pub fn claim_idle(&mut self) -> Option<usize> {
        let i = self.segs.iter().position(|s| !s.busy && !s.complete())?;
        self.segs[i].busy = true;
        Some(i)
    }

    /// Divide o segmento com mais bytes livres. Só divide se cada metade
    /// ficar com pelo menos `min` bytes. Devolve o índice do novo segmento,
    /// já marcado como ocupado.
    pub fn split(&mut self, min: u64) -> Option<usize> {
        let (i, s) = self
            .segs
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.complete())
            .max_by_key(|(_, s)| s.unclaimed())?;
        if s.unclaimed() < min.max(1) * 2 {
            return None;
        }
        let mid = s.next + s.unclaimed() / 2;
        let mut new = Seg::new(mid, s.end);
        new.busy = true;
        self.segs[i].end = mid;
        // Sempre no fim: os índices dos segmentos em uso não podem mudar.
        self.segs.push(new);
        Some(self.segs.len() - 1)
    }

    /// Reserva até `n` bytes para gravar. `None` = o segmento acabou
    /// (pode ter sido encurtado por uma divisão).
    pub fn reserve(&mut self, i: usize, n: u64) -> Option<(u64, u64)> {
        let s = &mut self.segs[i];
        let take = n.min(s.end - s.next);
        if take == 0 {
            return None;
        }
        let at = s.next;
        s.next += take;
        Some((at, take))
    }

    /// Confirma `n` bytes gravados (sempre em ordem, logo após `done`).
    pub fn commit(&mut self, i: usize, n: u64) {
        let s = &mut self.segs[i];
        s.done = (s.done + n).min(s.next);
    }

    /// A conexão do segmento parou: libera e descarta reservas não gravadas.
    pub fn release(&mut self, i: usize) {
        let s = &mut self.segs[i];
        s.busy = false;
        s.next = s.done;
    }

    /// Posição atual do segmento (de onde a conexão deve pedir) e fim.
    pub fn range(&self, i: usize) -> (u64, u64) {
        (self.segs[i].next, self.segs[i].end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_halves_unclaimed_part() {
        let mut t = Table::new(100);
        let a = t.claim_idle().unwrap();
        assert_eq!(t.reserve(a, 20), Some((0, 20)));
        let b = t.split(10).unwrap();
        // livres: 80 → metade em 20 + 40 = 60
        assert_eq!(t.range(a), (20, 60));
        assert_eq!(t.range(b), (60, 100));
        assert_eq!(t.busy_count(), 2);
    }

    #[test]
    fn split_respects_minimum() {
        let mut t = Table::new(30);
        t.claim_idle();
        assert!(t.split(16).is_none());
        assert!(t.split(15).is_some());
    }

    #[test]
    fn reserve_stops_at_shrunk_end() {
        let mut t = Table::new(100);
        let a = t.claim_idle().unwrap();
        t.split(1).unwrap(); // a = [0,50)
        assert_eq!(t.reserve(a, 70), Some((0, 50)));
        assert_eq!(t.reserve(a, 1), None);
    }

    #[test]
    fn commit_release_and_completion() {
        let mut t = Table::new(10);
        let a = t.claim_idle().unwrap();
        t.reserve(a, 6);
        t.commit(a, 4);
        t.release(a); // 2 bytes reservados não gravados são descartados
        assert_eq!(t.done_bytes(), 4);
        let a2 = t.claim_idle().unwrap();
        assert_eq!(t.range(a2), (4, 10));
        t.reserve(a2, 6);
        t.commit(a2, 6);
        assert!(t.is_complete());
        assert!(t.claim_idle().is_none());
    }

    #[test]
    fn saved_roundtrip_and_validation() {
        let mut t = Table::new(100);
        let a = t.claim_idle().unwrap();
        t.reserve(a, 30);
        t.commit(a, 30);
        t.split(1);
        let json = serde_json::to_string(t.segments()).unwrap();
        let back = Table::from_saved(100, serde_json::from_str(&json).unwrap()).unwrap();
        assert_eq!(back.done_bytes(), 30);
        assert_eq!(back.busy_count(), 0);
        assert!(Table::from_saved(99, serde_json::from_str(&json).unwrap()).is_none());
        let gap = vec![Seg::new(0, 10), Seg::new(20, 100)];
        assert!(Table::from_saved(100, gap).is_none());
    }

    #[test]
    fn zero_size_is_complete() {
        let t = Table::new(0);
        assert!(t.is_complete());
    }
}
