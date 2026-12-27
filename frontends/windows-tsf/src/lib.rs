#![cfg(windows)]

mod langbar;
mod pipe_client;
mod register;
mod text_service;

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, E_INVALIDARG, E_NOINTERFACE, HINSTANCE, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_core::{implement, IUnknown, Interface, Ref, GUID, HRESULT};

use crate::text_service::AzPinyinTextService;

/// CLSID for azpinyin TSF Text Input Processor: {A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C01}
pub const CLSID_AZPINYIN_TSF: GUID = GUID::from_u128(0xa7e3c4b1_9f2d_4c6e_8b51_2d7a4f9e3c01);
/// Language Profile GUID for azpinyin zh-CN: {A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C02}
pub const GUID_AZPINYIN_PROFILE: GUID = GUID::from_u128(0xa7e3c4b1_9f2d_4c6e_8b51_2d7a4f9e3c02);
/// PreservedKey GUID for Ctrl+Space (CN/EN toggle): {A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C11}
pub const GUID_PRESERVEDKEY_CTRL_SPACE: GUID = GUID::from_u128(0xa7e3c4b1_9f2d_4c6e_8b51_2d7a4f9e3c11);
/// PreservedKey GUID for Ctrl+. (CN/EN punctuation toggle): {A7E3C4B1-9F2D-4C6E-8B51-2D7A4F9E3C12}
pub const GUID_PRESERVEDKEY_CTRL_PERIOD: GUID = GUID::from_u128(0xa7e3c4b1_9f2d_4c6e_8b51_2d7a4f9e3c12);
pub const LANGID_ZH_CN: u16 = 0x0804;

pub static DLL_INSTANCE: AtomicIsize = AtomicIsize::new(0);
pub static DLL_REF_COUNT: AtomicU32 = AtomicU32::new(0);

#[implement(IClassFactory)]
struct ClassFactory;

impl IClassFactory_Impl for ClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<'_, IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        if ppvobject.is_null() || riid.is_null() {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            *ppvobject = std::ptr::null_mut();
        }
        if punkouter.is_some() {
            return Err(windows::Win32::Foundation::CLASS_E_NOAGGREGATION.into());
        }
        let service: IUnknown = AzPinyinTextService::new().into();
        let hr = unsafe { service.query(&*riid, ppvobject) };
        if hr.is_ok() {
            Ok(())
        } else {
            Err(hr.into())
        }
    }

    fn LockServer(&self, flock: windows_core::BOOL) -> windows_core::Result<()> {
        if flock.as_bool() {
            DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        } else {
            DLL_REF_COUNT.fetch_sub(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(
    hinst: HINSTANCE,
    reason: u32,
    _reserved: *mut c_void,
) -> windows_core::BOOL {
    if reason == DLL_PROCESS_ATTACH {
        DLL_INSTANCE.store(hinst.0 as isize, Ordering::SeqCst);
    }
    true.into()
}

#[unsafe(no_mangle)]
pub extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_INVALIDARG;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
        if *rclsid != CLSID_AZPINYIN_TSF {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IUnknown = ClassFactory.into();
        let hr = factory.query(&*riid, ppv);
        if hr.is_ok() {
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if DLL_REF_COUNT.load(Ordering::Relaxed) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    match register::register_server() {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    match register::unregister_server() {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}
