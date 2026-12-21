//! The shell item array can report success for SetAsyncMode while still
//! returning false from GetAsyncMode. Own the negotiation on the source STA,
//! leaving all formats, including performed effects, to the shell.
use super::*;
use std::cell::Cell;
use windows::Win32::{
    System::Com::{IAdviseSink, IBindCtx, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA},
    UI::Shell::{IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl},
};

// Some targets release their last reference without EndOperation. A weak
// flag covers both lifetimes without retaining the source or its Shell data.
pub struct Flight(std::rc::Weak<Cell<bool>>);

impl Flight {
    pub fn active(&self) -> bool {
        self.0.upgrade().is_some_and(|state| state.get())
    }
}

pub(super) fn wrap(inner: IDataObject) -> (IDataObject, Flight) {
    let active = Rc::new(Cell::new(false));
    let flight = Flight(Rc::downgrade(&active));
    let data = Outbound {
        inner,
        enabled: Cell::new(true),
        active,
    }
    .into();
    (data, flight)
}

// Both the delegated Shell object and the negotiation state belong to the
// source apartment. Explorer's background thread must use the COM proxy.
#[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
struct Outbound {
    inner: IDataObject,
    enabled: Cell<bool>,
    active: Rc<Cell<bool>>,
}

impl Outbound {
    fn finished(&self) {
        if self.active.replace(false) {
            // A move may complete well after DoDragDrop returned. Notify the
            // source STA even for targets that omit EndOperation.
            unsafe { crate::host::signal(crate::host::SHELL_DONE) };
        }
    }
}

impl Drop for Outbound {
    fn drop(&mut self) {
        self.finished();
    }
}

impl IDataObjectAsyncCapability_Impl for Outbound_Impl {
    fn SetAsyncMode(&self, enabled: BOOL) -> Result<()> {
        self.enabled.set(enabled.as_bool());
        Ok(())
    }
    fn GetAsyncMode(&self) -> Result<BOOL> {
        Ok(self.enabled.get().into())
    }
    fn StartOperation(&self, _: Ref<IBindCtx>) -> Result<()> {
        self.active.set(true);
        Ok(())
    }
    fn InOperation(&self) -> Result<BOOL> {
        Ok(self.active.get().into())
    }
    fn EndOperation(&self, _: HRESULT, _: Ref<IBindCtx>, _: u32) -> Result<()> {
        self.finished();
        Ok(())
    }
}

impl IDataObject_Impl for Outbound_Impl {
    fn GetData(&self, format: *const FORMATETC) -> Result<STGMEDIUM> {
        unsafe { self.inner.GetData(format) }
    }
    fn GetDataHere(&self, format: *const FORMATETC, medium: *mut STGMEDIUM) -> Result<()> {
        unsafe { self.inner.GetDataHere(format, medium) }
    }
    fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
        unsafe { self.inner.QueryGetData(format) }
    }
    fn GetCanonicalFormatEtc(&self, input: *const FORMATETC, output: *mut FORMATETC) -> HRESULT {
        unsafe { self.inner.GetCanonicalFormatEtc(input, output) }
    }
    fn SetData(
        &self,
        format: *const FORMATETC,
        medium: *const STGMEDIUM,
        release: BOOL,
    ) -> Result<()> {
        unsafe { self.inner.SetData(format, medium, release.as_bool()) }
    }
    fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
        unsafe { self.inner.EnumFormatEtc(direction) }
    }
    fn DAdvise(&self, format: *const FORMATETC, flags: u32, sink: Ref<IAdviseSink>) -> Result<u32> {
        unsafe { self.inner.DAdvise(format, flags, sink.as_ref()) }
    }
    fn DUnadvise(&self, connection: u32) -> Result<()> {
        unsafe { self.inner.DUnadvise(connection) }
    }
    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        unsafe { self.inner.EnumDAdvise() }
    }
}
