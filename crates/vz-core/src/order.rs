//! Estratégias de ordem da fila.
//!
//! A ordem aqui decide **o que o agendador baixa primeiro**, não só como a
//! lista aparece. Prioridade sempre vem antes da estratégia escolhida; empates
//! caem na posição manual e, por fim, no id (ordem estável e determinística).

use crate::model::{Link, LinkId, PackageId};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    /// Ordem definida pelo usuário (mover para cima, para o início…).
    #[default]
    Manual,
    /// Menos bytes restantes primeiro (termina mais coisas rápido).
    RemainingAsc,
    RemainingDesc,
    /// Menor tempo estimado primeiro (restante ÷ velocidade do histórico do
    /// host). Sem estimativa, vai para o fim. Ver [`sort_by_time`].
    Eta,
    /// Agrupa por host/fonte, em ordem alfabética.
    Host,
    /// Mais antigo primeiro.
    AddedAsc,
    AddedDesc,
    Name,
}

impl SortKey {
    pub const ALL: [SortKey; 8] = [
        SortKey::Manual,
        SortKey::RemainingAsc,
        SortKey::RemainingDesc,
        SortKey::Eta,
        SortKey::Host,
        SortKey::AddedAsc,
        SortKey::AddedDesc,
        SortKey::Name,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Manual => "Manual",
            SortKey::RemainingAsc => "Menor restante primeiro",
            SortKey::RemainingDesc => "Maior restante primeiro",
            SortKey::Eta => "Menor tempo primeiro",
            SortKey::Host => "Por fonte",
            SortKey::AddedAsc => "Mais antigos primeiro",
            SortKey::AddedDesc => "Mais recentes primeiro",
            SortKey::Name => "Por nome",
        }
    }
}

/// Tamanho desconhecido vai para o fim nas duas direções.
fn cmp_remaining(a: &Link, b: &Link, asc: bool) -> Ordering {
    match (a.remaining(), b.remaining()) {
        (Some(x), Some(y)) if asc => x.cmp(&y),
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn cmp_name(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

pub fn compare(key: SortKey, a: &Link, b: &Link) -> Ordering {
    let by_key = match key {
        // O tempo depende do histórico do host: ver `sort_by_time`.
        SortKey::Manual | SortKey::Eta => Ordering::Equal,
        SortKey::RemainingAsc => cmp_remaining(a, b, true),
        SortKey::RemainingDesc => cmp_remaining(a, b, false),
        SortKey::Host => a.host.cmp(&b.host),
        SortKey::AddedAsc => a.added_at.cmp(&b.added_at),
        SortKey::AddedDesc => b.added_at.cmp(&a.added_at),
        SortKey::Name => cmp_name(&a.name, &b.name),
    };
    b.priority
        .cmp(&a.priority)
        .then(by_key)
        .then(a.position.cmp(&b.position))
        .then(a.id.cmp(&b.id))
}

pub fn sort(links: &mut [Link], key: SortKey) {
    links.sort_by(|a, b| compare(key, a, b));
}

/// Menor tempo estimado primeiro. `speed(host)` = bytes/s esperados do host.
pub fn sort_by_time(links: &mut [Link], mut speed: impl FnMut(&str) -> Option<f64>) {
    sort(links, SortKey::Eta);
    links.sort_by_cached_key(|l| {
        let secs = match (l.remaining(), speed(&l.host).filter(|s| *s > 0.0)) {
            (Some(0), _) => 0,
            (Some(r), Some(s)) => (r as f64 / s * 1000.0) as u64,
            _ => u64::MAX,
        };
        (std::cmp::Reverse(l.priority), secs)
    });
}

/// Para onde levar os links escolhidos na ordem manual.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    Top,
    Up,
    Down,
    Bottom,
}

/// Troca cada escolhido com o vizinho não escolhido (blocos andam juntos).
fn step<T>(v: &mut [T], down: bool, chosen: impl Fn(&T) -> bool) {
    if down {
        v.reverse();
    }
    for i in 1..v.len() {
        if chosen(&v[i]) && !chosen(&v[i - 1]) {
            v.swap(i - 1, i);
        }
    }
    if down {
        v.reverse();
    }
}

/// Nova ordem de `links` (já na ordem atual) depois de mover `chosen`.
///
/// Início e fim valem para a lista toda. Subir e descer seguem o que a tela
/// mostra: links de um mesmo pacote trocam de lugar dentro dele; pacotes
/// inteiros (ou links de vários pacotes) trocam com o pacote vizinho.
pub fn shift(links: &[Link], chosen: &HashSet<LinkId>, to: Shift) -> Vec<LinkId> {
    let is = |l: &&Link| chosen.contains(&l.id);
    if matches!(to, Shift::Top | Shift::Bottom) {
        let (mut a, mut b): (Vec<&Link>, Vec<&Link>) = links.iter().partition(is);
        if to == Shift::Bottom {
            std::mem::swap(&mut a, &mut b);
        }
        return a.into_iter().chain(b).map(|l| l.id).collect();
    }
    let down = to == Shift::Down;
    let touched: HashSet<PackageId> = links.iter().filter(is).map(|l| l.package).collect();
    let inside = |l: &&Link| touched.contains(&l.package);
    let whole = links.iter().filter(inside).all(|l| chosen.contains(&l.id));
    if touched.len() == 1 && !whole {
        let mut members: Vec<LinkId> = links.iter().filter(inside).map(|l| l.id).collect();
        step(&mut members, down, |id| chosen.contains(id));
        let mut next = members.into_iter();
        return links
            .iter()
            .map(|l| {
                if inside(&l) {
                    next.next().unwrap_or(l.id)
                } else {
                    l.id
                }
            })
            .collect();
    }
    let mut seen = HashSet::new();
    let mut packages: Vec<PackageId> = links
        .iter()
        .map(|l| l.package)
        .filter(|p| seen.insert(*p))
        .collect();
    step(&mut packages, down, |p| touched.contains(p));
    packages
        .into_iter()
        .flat_map(|p| links.iter().filter(move |l| l.package == p).map(|l| l.id))
        .collect()
}

/// Escolhe até `slots` links para iniciar, respeitando a ordem e o limite de
/// downloads simultâneos por host (`host_free(host)` = vagas livres no host,
/// já descontando os que estão ativos).
pub fn pick_next(
    ordered: &[Link],
    slots: usize,
    mut host_free: impl FnMut(&str) -> usize,
) -> Vec<&Link> {
    let mut used: std::collections::HashMap<&str, usize> = Default::default();
    let mut out = Vec::new();
    for l in ordered.iter().filter(|l| l.state.is_runnable()) {
        if out.len() >= slots {
            break;
        }
        let n = used.entry(l.host.as_str()).or_default();
        if *n < host_free(&l.host) {
            *n += 1;
            out.push(l);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LinkId, LinkState, PackageId, Priority};

    fn link(id: i64, host: &str, size: Option<u64>, done: u64, added: i64) -> Link {
        Link {
            id: LinkId(id),
            package: PackageId(1),
            url: format!("https://{host}/{id}"),
            host: host.into(),
            name: format!("arquivo{id}"),
            size,
            done,
            state: LinkState::Queued,
            priority: Priority::Normal,
            position: id,
            added_at: added,
            expected_hash: None,
            speed_limit: None,
            password: None,
        }
    }

    fn ids(v: &[Link]) -> Vec<i64> {
        v.iter().map(|l| l.id.0).collect()
    }

    #[test]
    fn remaining_ascending_unknown_last() {
        let mut v = vec![
            link(1, "a", Some(100), 0, 0),
            link(2, "a", None, 0, 0),
            link(3, "a", Some(100), 90, 0), // falta 10
            link(4, "a", Some(50), 0, 0),
        ];
        sort(&mut v, SortKey::RemainingAsc);
        assert_eq!(ids(&v), [3, 4, 1, 2]);
        sort(&mut v, SortKey::RemainingDesc);
        assert_eq!(ids(&v), [1, 4, 3, 2]);
    }

    #[test]
    fn priority_beats_strategy() {
        let mut v = vec![link(1, "a", Some(1), 0, 0), link(2, "a", Some(999), 0, 0)];
        v[1].priority = Priority::High;
        sort(&mut v, SortKey::RemainingAsc);
        assert_eq!(ids(&v), [2, 1]);
    }

    #[test]
    fn manual_uses_position_then_id() {
        let mut v = vec![
            link(1, "a", None, 0, 0),
            link(2, "a", None, 0, 0),
            link(3, "a", None, 0, 0),
        ];
        v[2].position = -1;
        sort(&mut v, SortKey::Manual);
        assert_eq!(ids(&v), [3, 1, 2]);
    }

    #[test]
    fn shortest_time_first() {
        let mut v = vec![
            link(1, "lento", Some(100), 0, 0),  // 100 s
            link(2, "novo", Some(1), 0, 0),     // sem histórico
            link(3, "rapido", Some(500), 0, 0), // 5 s
            link(4, "lento", None, 0, 0),
        ];
        let speed = |h: &str| match h {
            "lento" => Some(1.0),
            "rapido" => Some(100.0),
            _ => None,
        };
        sort_by_time(&mut v, speed);
        assert_eq!(ids(&v), [3, 1, 2, 4]);
        v[3].priority = Priority::High;
        sort_by_time(&mut v, speed);
        assert_eq!(ids(&v), [4, 3, 1, 2]);
    }

    #[test]
    fn shift_moves_links_and_packages() {
        // Pacotes: 1 = {1, 2, 3}, 2 = {4}, 3 = {5, 6}
        let v: Vec<Link> = [(1, 1), (2, 1), (3, 1), (4, 2), (5, 3), (6, 3)]
            .map(|(id, p)| Link {
                package: PackageId(p),
                ..link(id, "a", None, 0, 0)
            })
            .to_vec();
        let go = |sel: &[i64], to| -> Vec<i64> {
            let sel = sel.iter().map(|i| LinkId(*i)).collect();
            shift(&v, &sel, to).iter().map(|l| l.0).collect()
        };
        // Dentro do pacote
        assert_eq!(go(&[3], Shift::Up), [1, 3, 2, 4, 5, 6]);
        assert_eq!(go(&[1, 2], Shift::Down), [3, 1, 2, 4, 5, 6]);
        assert_eq!(go(&[1], Shift::Up), [1, 2, 3, 4, 5, 6]);
        // Pacote inteiro
        assert_eq!(go(&[4], Shift::Up), [4, 1, 2, 3, 5, 6]);
        assert_eq!(go(&[4], Shift::Down), [1, 2, 3, 5, 6, 4]);
        // Links de pacotes diferentes levam os pacotes
        assert_eq!(go(&[4, 6], Shift::Up), [4, 5, 6, 1, 2, 3]);
        // Lista toda
        assert_eq!(go(&[6, 2], Shift::Top), [2, 6, 1, 3, 4, 5]);
        assert_eq!(go(&[1, 4], Shift::Bottom), [2, 3, 5, 6, 1, 4]);
    }

    #[test]
    fn host_and_added() {
        let mut v = vec![
            link(1, "z.com", None, 0, 5),
            link(2, "a.com", None, 0, 9),
            link(3, "m.com", None, 0, 1),
        ];
        sort(&mut v, SortKey::Host);
        assert_eq!(ids(&v), [2, 3, 1]);
        sort(&mut v, SortKey::AddedAsc);
        assert_eq!(ids(&v), [3, 1, 2]);
        sort(&mut v, SortKey::AddedDesc);
        assert_eq!(ids(&v), [2, 1, 3]);
    }

    #[test]
    fn pick_respects_slots_host_limits_and_state() {
        let mut v = vec![
            link(1, "free.com", None, 0, 0),
            link(2, "free.com", None, 0, 0),
            link(3, "fast.com", None, 0, 0),
            link(4, "fast.com", None, 0, 0),
            link(5, "fast.com", None, 0, 0),
        ];
        v[3].state = LinkState::Paused;
        let lim = |h: &str| if h == "free.com" { 1 } else { 8 };
        let got: Vec<i64> = pick_next(&v, 3, lim).iter().map(|l| l.id.0).collect();
        assert_eq!(got, [1, 3, 5]);
        let got: Vec<i64> = pick_next(&v, 1, lim).iter().map(|l| l.id.0).collect();
        assert_eq!(got, [1]);
    }
}
