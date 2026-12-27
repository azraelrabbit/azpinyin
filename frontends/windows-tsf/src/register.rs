use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{HMODULE, MAX_PATH};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, ITfCategoryMgr,
    ITfInputProcessorProfileMgr, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT, GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT, GUID_TFCAT_TIPCAP_UIELEMENTENABLED, GUID_TFCAT_TIP_KEYBOARD,
};
use windows_core::{GUID, PCWSTR};

use crate::{CLSID_AZPINYIN_TSF, DLL_INSTANCE, GUID_AZPINYIN_PROFILE, LANGID_ZH_CN};

const DISPLAY_NAME: &str = "azpinyin 中文拼音";

fn clsid_string() -> String {
    format!("{{{:?}}}", CLSID_AZPINYIN_TSF)
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn dll_module_path() -> String {
    let raw_inst = DLL_INSTANCE.load(Ordering::SeqCst);
    let hmod = HMODULE(raw_inst as *mut _);
    let mut buf = vec![0u16; MAX_PATH as usize * 2];
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

fn set_reg_sz(parent: HKEY, subkey: &str, name: Option<&str>, value: &str) -> windows_core::Result<()> {
    let sub_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            parent,
            PCWSTR(sub_w.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()?;
    }

    let val_w = to_wide(value);
    let bytes = unsafe {
        std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2)
    };
    let name_w = name.map(to_wide);
    let name_ptr = name_w
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());

    let res = unsafe { RegSetValueExW(hkey, name_ptr, None, REG_SZ, Some(bytes)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    res.ok()
}

fn categories() -> [GUID; 6] {
    [
        GUID_TFCAT_TIP_KEYBOARD,
        GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
        GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
        GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
        GUID_TFCAT_TIPCAP_SECUREMODE,
        GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT,
    ]
}

pub fn register_server() -> windows_core::Result<()> {
    let clsid_key = format!("SOFTWARE\\Classes\\CLSID\\{}", clsid_string());
    let inproc_key = format!("{clsid_key}\\InprocServer32");
    let dll_path = dll_module_path();

    set_reg_sz(HKEY_LOCAL_MACHINE, &clsid_key, None, DISPLAY_NAME)?;
    set_reg_sz(HKEY_LOCAL_MACHINE, &inproc_key, None, &dll_path)?;
    set_reg_sz(HKEY_LOCAL_MACHINE, &inproc_key, Some("ThreadingModel"), "Apartment")?;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let res = (|| -> windows_core::Result<()> {
        let profile_mgr: ITfInputProcessorProfileMgr =
            unsafe { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)? };
        let desc_w: Vec<u16> = OsStr::new(DISPLAY_NAME).encode_wide().collect();
        let icon_file_w: Vec<u16> = OsStr::new(&dll_path).encode_wide().collect();
        unsafe {
            profile_mgr.RegisterProfile(
                &CLSID_AZPINYIN_TSF,
                LANGID_ZH_CN,
                &GUID_AZPINYIN_PROFILE,
                &desc_w,
                &icon_file_w,
                0,
                windows::Win32::UI::Input::KeyboardAndMouse::HKL::default(),
                0,
                true,
                0,
            )?;
        }

        let cat_mgr: ITfCategoryMgr =
            unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)? };
        for cat in categories() {
            unsafe {
                cat_mgr.RegisterCategory(&CLSID_AZPINYIN_TSF, &cat, &CLSID_AZPINYIN_TSF)?;
            }
        }
        Ok(())
    })();

    unsafe {
        CoUninitialize();
    }
    res
}

pub fn unregister_server() -> windows_core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let _ = (|| -> windows_core::Result<()> {
        let cat_mgr: ITfCategoryMgr =
            unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)? };
        for cat in categories() {
            let _ = unsafe { cat_mgr.UnregisterCategory(&CLSID_AZPINYIN_TSF, &cat, &CLSID_AZPINYIN_TSF) };
        }
        let profile_mgr: ITfInputProcessorProfileMgr =
            unsafe { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)? };
        let _ = unsafe {
            profile_mgr.UnregisterProfile(
                &CLSID_AZPINYIN_TSF,
                LANGID_ZH_CN,
                &GUID_AZPINYIN_PROFILE,
                0,
            )
        };
        Ok(())
    })();

    unsafe {
        CoUninitialize();
    }

    let clsid_key = to_wide(&format!("SOFTWARE\\Classes\\CLSID\\{}", clsid_string()));
    unsafe {
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(clsid_key.as_ptr()));
    }
    Ok(())
}
