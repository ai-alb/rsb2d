//! The voice as a Windows (SAPI 5) system voice (`design.md` D12): a small COM server that other programs load. It holds
//! no voice of its own: `pipe.rs` asks the app for the sound. Built as x64 and x86; `Install` puts both in the data folder.
#![cfg(windows)]
#![allow(non_snake_case)]
// LNK4104: COM wants `DllCanUnloadNow` exported PRIVATE, which Rust cannot say; nothing links to this DLL by name
#![allow(linker_messages)]

mod engine;
mod pipe;

use std::ffi::c_void;

use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, S_FALSE};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};

/// The class of the engine: what the voice's registry entry points to.
pub const CLSID: GUID = GUID::from_u128(0x3c1f9a52_7d4e_4b8a_9e21_5a6b0c8d2f17);

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let engine: IUnknown = engine::Engine::default().into();
        // SAFETY: the caller's pointers, passed on
        unsafe { engine.query(iid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Called by COM with valid pointers or null.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, iid: *const GUID, object: *mut *mut c_void) -> HRESULT {
    if class.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    // SAFETY: not null
    if unsafe { *class } != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    // SAFETY: not null
    unsafe { factory.query(iid, object) }
}

/// The DLL stays until its program ends.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
