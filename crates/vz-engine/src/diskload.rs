//! Ocupação dos discos para a admissão automática de extrações.
//!
//! No Windows lê o contador `\PhysicalDisk(*)\% Idle Time` (o mesmo do
//! Gerenciador de Tarefas) e devolve a ocupação do disco **mais ocupado**:
//! a média `_Total` esconderia um disco saturado ao lado de outro parado.
//! Nos outros sistemas não há leitura e o critério fica desligado.

/// Mede a ocupação entre duas chamadas a [`DiskLoad::busy_percent`].
pub struct DiskLoad {
    #[cfg(windows)]
    pdh: Option<pdh::Query>,
}

impl DiskLoad {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            pdh: pdh::Query::open(),
        }
    }

    /// Ocupação (0 a 100) do disco mais ocupado desde a leitura anterior.
    /// `None` na primeira leitura, sem contador disponível ou fora do Windows.
    pub fn busy_percent(&mut self) -> Option<f64> {
        #[cfg(windows)]
        {
            self.pdh.as_mut()?.busiest()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

impl Default for DiskLoad {
    fn default() -> Self {
        Self::new()
    }
}

/// Ocupação a partir dos tempos ociosos de cada disco (`_Total` é ignorado).
pub fn busiest_from_idle<'a>(items: impl IntoIterator<Item = (&'a str, f64)>) -> Option<f64> {
    items
        .into_iter()
        .filter(|(name, _)| *name != "_Total")
        .map(|(_, idle)| (100.0 - idle).clamp(0.0, 100.0))
        .fold(None, |max: Option<f64>, b| {
            Some(max.map_or(b, |m| m.max(b)))
        })
}

#[cfg(windows)]
mod pdh {
    use windows_sys::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
    };

    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    /// Não corta em 100 (ausente no windows-sys 0.59).
    const PDH_FMT_NOCAP100: u32 = 0x0000_8000;

    pub struct Query {
        query: isize,
        counter: isize,
        primed: bool,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl Query {
        pub fn open() -> Option<Self> {
            // SAFETY: ponteiros de saída válidos; a string termina em zero.
            unsafe {
                let mut query = 0;
                if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                    return None;
                }
                let mut counter = 0;
                let path = wide("\\PhysicalDisk(*)\\% Idle Time");
                if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 {
                    PdhCloseQuery(query);
                    return None;
                }
                let mut q = Query {
                    query,
                    counter,
                    primed: false,
                };
                q.primed = PdhCollectQueryData(query) == 0;
                Some(q)
            }
        }

        pub fn busiest(&mut self) -> Option<f64> {
            // SAFETY: o buffer tem o tamanho pedido pelo próprio PDH e os
            // nomes apontam para dentro dele enquanto é lido.
            unsafe {
                if PdhCollectQueryData(self.query) != 0 {
                    return None;
                }
                if !std::mem::replace(&mut self.primed, true) {
                    return None;
                }
                let fmt = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
                let (mut size, mut count) = (0u32, 0u32);
                let r = PdhGetFormattedCounterArrayW(
                    self.counter,
                    fmt,
                    &mut size,
                    &mut count,
                    std::ptr::null_mut(),
                );
                if r != PDH_MORE_DATA || size == 0 {
                    return None;
                }
                let item = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                let mut buf = vec![0u64; (size as usize).div_ceil(8).max(item.div_ceil(8))];
                let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                if PdhGetFormattedCounterArrayW(self.counter, fmt, &mut size, &mut count, items)
                    != 0
                {
                    return None;
                }
                let list = std::slice::from_raw_parts(items, count as usize);
                let names: Vec<(String, f64)> = list
                    .iter()
                    .filter(|i| i.FmtValue.CStatus == 0)
                    .map(|i| {
                        let mut len = 0;
                        while *i.szName.add(len) != 0 {
                            len += 1;
                        }
                        let name =
                            String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len));
                        (name, i.FmtValue.Anonymous.doubleValue)
                    })
                    .collect();
                super::busiest_from_idle(names.iter().map(|(n, v)| (n.as_str(), *v)))
            }
        }
    }

    impl Drop for Query {
        fn drop(&mut self) {
            // SAFETY: a consulta foi aberta em `open` e é fechada uma vez.
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busiest_disk_wins_over_total() {
        let v = busiest_from_idle([("0 C:", 95.0), ("1 D:", 12.0), ("_Total", 53.5)]);
        assert_eq!(v, Some(88.0));
        assert_eq!(busiest_from_idle([("_Total", 10.0)]), None);
        assert_eq!(busiest_from_idle([("0 C:", 130.0)]), Some(0.0));
    }

    #[cfg(windows)]
    #[test]
    fn reads_real_counter() {
        let mut d = DiskLoad::new();
        let _ = d.busy_percent();
        std::thread::sleep(std::time::Duration::from_millis(300));
        if let Some(b) = d.busy_percent() {
            assert!((0.0..=100.0).contains(&b));
        }
    }
}
