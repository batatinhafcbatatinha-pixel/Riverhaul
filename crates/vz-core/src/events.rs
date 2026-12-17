//! Barramento de eventos do núcleo.
//!
//! UI, API (WebSocket) e CLI assinam o mesmo canal. Quem fica para trás perde
//! eventos antigos (`Lagged`) e deve pedir um snapshot novo ao núcleo; por
//! isso os eventos carregam estado absoluto (bytes feitos), não deltas.

use crate::model::{LinkId, LinkState, PackageId};
use serde::Serialize;
use tokio::sync::broadcast;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    LinksAdded {
        package: PackageId,
        links: Vec<LinkId>,
    },
    LinksRemoved {
        links: Vec<LinkId>,
    },
    StateChanged {
        link: LinkId,
        state: LinkState,
    },
    Progress {
        link: LinkId,
        done: u64,
        size: Option<u64>,
        speed: f64,
    },
    /// Totais da sessão, emitido periodicamente.
    Totals {
        speed: f64,
        active: usize,
        queued: usize,
    },
    PackageFinished {
        package: PackageId,
    },
    /// O download não começou por falta de espaço (vem antes do
    /// `StateChanged` para `Failed`). A interface oferece liberar espaço,
    /// trocar a pasta ou baixar mesmo assim.
    NoSpace {
        link: LinkId,
        need: u64,
        free: u64,
    },
    /// Falta senha: o link pede (`archive: false`) ou o arquivo baixado é um
    /// compactado protegido (`archive: true`). A interface pede a senha do
    /// pacote.
    PasswordNeeded {
        package: PackageId,
        /// Nome do arquivo ou do link.
        file: String,
        archive: bool,
        message: String,
    },
    /// Plugins recarregados (pasta `plugins/` mudou). `loaded`: "Nome versão";
    /// `errors`: "arquivo: erro" (a versão anterior continua ativa).
    PluginsChanged {
        loaded: Vec<String>,
        removed: Vec<String>,
        errors: Vec<String>,
    },
    /// As contas do cofre foram consultadas nos sites (situação, validade,
    /// tráfego). A interface relê a lista.
    AccountsChecked {
        domains: Vec<String>,
    },
    /// Algo que o usuário precisa ver (disco cheio, conta expirada…).
    Notice {
        level: NoticeLevel,
        text: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Event>,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new(1024)
    }
}

impl Bus {
    pub fn new(capacity: usize) -> Self {
        Self {
            tx: broadcast::channel(capacity.max(1)).0,
        }
    }

    /// Publica; sem ninguém ouvindo, o evento é descartado (não é erro).
    pub fn emit(&self, e: Event) {
        let _ = self.tx.send(e);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fan_out_and_no_listener_is_ok() {
        let bus = Bus::default();
        bus.emit(Event::PackageFinished {
            package: PackageId(0),
        });
        let mut a = bus.subscribe();
        let mut b = bus.subscribe();
        let e = Event::StateChanged {
            link: LinkId(7),
            state: LinkState::Finished,
        };
        bus.emit(e.clone());
        assert_eq!(a.try_recv().unwrap(), e);
        assert_eq!(b.try_recv().unwrap(), e);
    }

    #[test]
    fn serializes_for_api() {
        let e = Event::Progress {
            link: LinkId(3),
            done: 10,
            size: Some(20),
            speed: 1.5,
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"type":"progress","link":3,"done":10,"size":20,"speed":1.5}"#
        );
    }
}
