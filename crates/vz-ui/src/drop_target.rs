//! Soltar links e arquivos na janela (Windows).
//!
//! O winit só entrega arquivos soltos. Um link arrastado do navegador chega
//! como texto, então a janela registra um `IDropTarget` próprio que entende
//! os dois. Tudo acontece na thread da interface (COM em apartamento único).

use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HGLOBAL, HWND, POINTL};
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP,
    CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

#[derive(Clone, Debug, PartialEq)]
pub enum Dropped {
    Files(Vec<PathBuf>),
    Text(String),
}

/// Passa a receber o que for solto em `hwnd`, no lugar do alvo do winit.
pub fn register(hwnd: isize, on_drop: impl Fn(Dropped) + 'static) -> Result<()> {
    let hwnd = HWND(hwnd as *mut _);
    let target: IDropTarget = Target {
        on_drop: Box::new(on_drop),
        accepts: Cell::new(false),
    }
    .into();
    // SAFETY: `hwnd` é a janela viva desta thread; o OLE guarda a própria
    // referência ao alvo. Falhar em revogar só quer dizer que não havia alvo.
    unsafe {
        let _ = RevokeDragDrop(hwnd);
        RegisterDragDrop(hwnd, &target)
    }
}

#[implement(IDropTarget)]
struct Target {
    on_drop: Box<dyn Fn(Dropped)>,
    accepts: Cell<bool>,
}

fn format(id: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: id,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// Pede um formato ao objeto e libera a memória depois de ler.
fn with_global<T>(
    data: &IDataObject,
    id: u16,
    read: impl FnOnce(HGLOBAL) -> Option<T>,
) -> Option<T> {
    // SAFETY: o meio é HGLOBAL (só pedimos esse tipo) e é liberado uma vez.
    unsafe {
        let mut medium: STGMEDIUM = data.GetData(&format(id)).ok()?;
        let out = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            read(medium.u.hGlobal)
        } else {
            None
        };
        ReleaseStgMedium(&mut medium);
        out
    }
}

fn files(global: HGLOBAL) -> Option<Vec<PathBuf>> {
    let drop = HDROP(global.0);
    // SAFETY: `drop` vem de um CF_HDROP; os tamanhos vêm da própria API.
    let list: Vec<PathBuf> = unsafe {
        (0..DragQueryFileW(drop, u32::MAX, None))
            .map(|i| {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut buf));
                OsString::from_wide(&buf[..len]).into()
            })
            .collect()
    };
    (!list.is_empty()).then_some(list)
}

fn text(global: HGLOBAL) -> Option<String> {
    // SAFETY: lê no máximo `GlobalSize` bytes, com o bloco travado.
    unsafe {
        let ptr = GlobalLock(global) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(ptr, GlobalSize(global) / 2);
        let end = units.iter().position(|c| *c == 0).unwrap_or(units.len());
        let s = String::from_utf16_lossy(&units[..end]);
        let _ = GlobalUnlock(global);
        (!s.trim().is_empty()).then_some(s)
    }
}

fn read(data: &IDataObject) -> Option<Dropped> {
    with_global(data, CF_HDROP.0, files)
        .map(Dropped::Files)
        .or_else(|| with_global(data, CF_UNICODETEXT.0, text).map(Dropped::Text))
}

fn has(data: &IDataObject, id: u16) -> bool {
    // SAFETY: consulta simples, sem transferir memória.
    unsafe { data.QueryGetData(&format(id)).is_ok() }
}

impl Target_Impl {
    /// Copiar ou, se a origem só oferece isso, criar vínculo.
    fn set_effect(&self, effect: *mut DROPEFFECT) {
        // SAFETY: o OLE passa um ponteiro válido com os efeitos permitidos.
        unsafe {
            let allowed = *effect;
            *effect = if !self.accepts.get() {
                DROPEFFECT_NONE
            } else if allowed.0 & DROPEFFECT_COPY.0 != 0 {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT(allowed.0 & DROPEFFECT_LINK.0)
            };
        }
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.accepts.set(
            data.as_ref()
                .is_some_and(|d| has(d, CF_HDROP.0) || has(d, CF_UNICODETEXT.0)),
        );
        self.set_effect(effect);
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.set_effect(effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.accepts.set(false);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.set_effect(effect);
        self.accepts.set(false);
        if let Some(d) = data.as_ref().and_then(read) {
            (self.on_drop)(d);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use windows::Win32::Foundation::{DV_E_FORMATETC, E_NOTIMPL, S_OK};
    use windows::Win32::System::Com::{
        IAdviseSink, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, STGMEDIUM_0,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};

    /// Origem de arraste com um único formato, como o navegador ou o Explorer.
    #[implement(IDataObject)]
    struct Source {
        id: u16,
        bytes: Vec<u8>,
    }

    #[allow(non_snake_case)]
    impl IDataObject_Impl for Source_Impl {
        fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
            unsafe {
                if (*f).cfFormat != self.id {
                    return Err(DV_E_FORMATETC.into());
                }
                let g = GlobalAlloc(GMEM_MOVEABLE, self.bytes.len())?;
                std::ptr::copy_nonoverlapping(
                    self.bytes.as_ptr(),
                    GlobalLock(g) as *mut u8,
                    self.bytes.len(),
                );
                let _ = GlobalUnlock(g);
                Ok(STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    u: STGMEDIUM_0 { hGlobal: g },
                    pUnkForRelease: std::mem::ManuallyDrop::new(None),
                })
            }
        }
        fn QueryGetData(&self, f: *const FORMATETC) -> windows::core::HRESULT {
            if unsafe { (*f).cfFormat } == self.id {
                S_OK
            } else {
                DV_E_FORMATETC
            }
        }
        fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn GetCanonicalFormatEtc(
            &self,
            _: *const FORMATETC,
            _: *mut FORMATETC,
        ) -> windows::core::HRESULT {
            E_NOTIMPL
        }
        fn SetData(
            &self,
            _: *const FORMATETC,
            _: *const STGMEDIUM,
            _: windows::core::BOOL,
        ) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn EnumFormatEtc(&self, _: u32) -> Result<IEnumFORMATETC> {
            Err(E_NOTIMPL.into())
        }
        fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<'_, IAdviseSink>) -> Result<u32> {
            Err(E_NOTIMPL.into())
        }
        fn DUnadvise(&self, _: u32) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
            Err(E_NOTIMPL.into())
        }
    }

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    /// Arrasta e solta pelo COM, como o Windows faz. Devolve o que chegou e
    /// o efeito mostrado no cursor.
    fn drag(id: u16, bytes: Vec<u8>) -> (Option<Dropped>, DROPEFFECT) {
        let got = Rc::new(Cell::new(None));
        let sink = got.clone();
        let target: IDropTarget = Target {
            on_drop: Box::new(move |d| sink.set(Some(d))),
            accepts: Cell::new(false),
        }
        .into();
        let data: IDataObject = Source { id, bytes }.into();
        let at = POINTL::default();
        let mut effect = DROPEFFECT_COPY | DROPEFFECT_LINK;
        unsafe {
            target
                .DragEnter(&data, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                .unwrap();
            let shown = effect;
            let mut effect = DROPEFFECT_COPY | DROPEFFECT_LINK;
            target
                .Drop(&data, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                .unwrap();
            (got.take(), shown)
        }
    }

    #[test]
    fn link_dragged_from_a_browser() {
        let (got, effect) = drag(CF_UNICODETEXT.0, wide("https://exemplo.org/f/ação"));
        assert_eq!(
            got,
            Some(Dropped::Text("https://exemplo.org/f/ação".into()))
        );
        assert_eq!(effect, DROPEFFECT_COPY);
    }

    #[test]
    fn files_dragged_from_explorer() {
        // DROPFILES: deslocamento da lista (20), ponto, área, Unicode.
        let mut bytes = Vec::new();
        for v in [20u32, 0, 0, 0, 1] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(wide(r"C:\a\lista.txt"));
        bytes.extend(wide(r"C:\a\b.dlc"));
        bytes.extend([0, 0]);
        let (got, _) = drag(CF_HDROP.0, bytes);
        assert_eq!(
            got,
            Some(Dropped::Files(vec![
                r"C:\a\lista.txt".into(),
                r"C:\a\b.dlc".into()
            ]))
        );
    }

    #[test]
    fn other_formats_are_refused() {
        let (got, effect) = drag(2 /* CF_BITMAP */, vec![0; 8]);
        assert_eq!(got, None);
        assert_eq!(effect, DROPEFFECT_NONE);
    }
}
