//! Estratégias de ordem da fila.
//!
//! A ordem aqui decide **o que o agendador baixa primeiro**, não só como a
//! lista aparece. Prioridade sempre vem antes da estratégia escolhida; empates
//! caem na posição manual e, por fim, no id (ordem estável e determinística).

use crate::model::Link;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    /// Ordem definida arrastando itens.
    #[default]
    Manual,
    /// Menos bytes restantes primeiro (termina mais coisas rápido).
    RemainingAsc,
    RemainingDesc,
    /// Agrupa por host/fonte, em ordem alfabética.
    Host,
    /// Mais antigo primeiro.
    AddedAsc,
    AddedDesc,
    Name,
}

impl SortKey {
    pub const ALL: [SortKey; 7] = [
        SortKey::Manual,
        SortKey::RemainingAsc,
        SortKey::RemainingDesc,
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
        SortKey::Manual => Ordering::Equal,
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
