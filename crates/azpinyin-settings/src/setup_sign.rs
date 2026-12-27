#![cfg(windows)]

//! Native zero-PowerShell setup helper for the Windows NSIS installer/uninstaller:
//! - `--setup-stop`          : gracefully ask running `azpinyin-daemon` to flush `user_dict.tsv` and exit
//! - `--setup-sign <f1> ...` : create/reuse 10-year local self-signed Code Signing cert (CryptoAPI),
//!                             import into LocalMachine\Root & TrustedPublisher, and Authenticode-sign PE files (`mssign32.dll`)
//! - `--setup-cleanup-certs` : remove the local self-signed cert & machine key container on uninstall

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::thread;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_COMMAND};

const CERT_COMMON_NAME: &str = "azpinyin Local Code Signing";
const CERT_SUBJECT_X500: &str = "CN=azpinyin Local Code Signing";
const KEY_CONTAINER_NAME: &str = "azpinyin-local-codesign";
const TRAY_CMD_QUIT: usize = 2099;

const X509_ASN_ENCODING: u32 = 0x0000_0001;
const PKCS_7_ASN_ENCODING: u32 = 0x0001_0000;
const CERT_X500_NAME_STR: u32 = 3;
const CERT_STORE_PROV_SYSTEM_W: *const c_void = 10 as *const c_void;
const CERT_SYSTEM_STORE_LOCAL_MACHINE: u32 = 0x0002_0000;
const CERT_STORE_ADD_REPLACE_EXISTING: u32 = 3;
const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;
const CERT_KEY_PROV_INFO_PROP_ID: u32 = 2;

const PROV_RSA_AES: u32 = 24;
const AT_SIGNATURE: u32 = 2;
const CRYPT_NEWKEYSET: u32 = 0x0000_0008;
const CRYPT_DELETEKEYSET: u32 = 0x0000_0010;
const CRYPT_MACHINE_KEYSET: u32 = 0x0000_0020;
const CRYPT_EXPORTABLE: u32 = 0x0000_0001;
const CRYPT_ENCODE_ALLOC_FLAG: u32 = 0x8000;
const X509_ENHANCED_KEY_USAGE: *const i8 = 36 as *const i8;

const SIGNER_SUBJECT_FILE: u32 = 0x01;
const SIGNER_CERT_STORE: u32 = 0x02;
const SIGNER_CERT_POLICY_STORE: u32 = 0x01;
const SIGNER_NO_ATTR: u32 = 0x00;
const CALG_SHA_256: u32 = 0x0000_800C;

#[repr(C)]
struct CryptoApiBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[repr(C)]
struct CryptAlgorithmIdentifier {
    psz_obj_id: *const i8,
    parameters: CryptoApiBlob,
}

#[repr(C)]
struct CryptKeyProvInfo {
    pwsz_container_name: *const u16,
    pwsz_prov_name: *const u16,
    dw_prov_type: u32,
    dw_flags: u32,
    c_prov_param: u32,
    rg_prov_param: *mut c_void,
    dw_key_spec: u32,
}

#[repr(C)]
struct CertExtension {
    psz_obj_id: *const i8,
    f_critical: i32,
    value: CryptoApiBlob,
}

#[repr(C)]
struct CertExtensions {
    c_extension: u32,
    rg_extension: *mut CertExtension,
}

#[repr(C)]
struct CertEnhKeyUsage {
    c_usage_identifier: u32,
    rgpsz_usage_identifier: *mut *const i8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[repr(C)]
struct SignerFileInfo {
    cb_size: u32,
    pwsz_file_name: *const u16,
    h_file: *mut c_void,
}

#[repr(C)]
struct SignerSubjectInfo {
    cb_size: u32,
    pdw_index: *mut u32,
    dw_subject_choice: u32,
    p_signer_file_info: *mut SignerFileInfo,
}

#[repr(C)]
struct SignerCertStoreInfo {
    cb_size: u32,
    p_signing_cert: *const c_void,
    dw_cert_policy: u32,
    h_cert_store: *mut c_void,
}

#[repr(C)]
struct SignerCert {
    cb_size: u32,
    dw_cert_choice: u32,
    p_cert_store_info: *mut SignerCertStoreInfo,
    hwnd: *mut c_void,
}

#[repr(C)]
struct SignerSignatureInfo {
    cb_size: u32,
    algid_hash: u32,
    dw_attr_choice: u32,
    p_attr_authcode: *mut c_void,
    ps_authenticated: *mut c_void,
    ps_unauthenticated: *mut c_void,
}

type SignerSignEx2Fn = unsafe extern "system" fn(
    dw_flags: u32,
    p_subject_info: *mut SignerSubjectInfo,
    p_signer_cert: *mut SignerCert,
    p_signature_info: *mut SignerSignatureInfo,
    p_provider_info: *mut c_void,
    dw_timestamp_flags: u32,
    psz_timestamp_algorithm_oid: *const i8,
    pwsz_http_time_stamper: *const u16,
    ps_request: *mut c_void,
    p_sip_data: *mut c_void,
    pp_signer_context: *mut *mut c_void,
    p_crypto_policy: *mut c_void,
    p_sign_callback_info: *mut c_void,
    p_reserved: *mut c_void,
) -> i32;

type SignerFreeSignerContextFn = unsafe extern "system" fn(p_signer_context: *mut c_void) -> i32;

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertOpenStore(
        lpsz_store_provider: *const c_void,
        dw_encoding_type: u32,
        h_crypt_prov: usize,
        dw_flags: u32,
        pv_para: *const c_void,
    ) -> *mut c_void;
    fn CertCloseStore(h_cert_store: *mut c_void, dw_flags: u32) -> i32;
    fn CertEnumCertificatesInStore(
        h_cert_store: *mut c_void,
        p_prev_cert_context: *const c_void,
    ) -> *const c_void;
    fn CertDuplicateCertificateContext(p_cert_context: *const c_void) -> *const c_void;
    fn CertFreeCertificateContext(p_cert_context: *const c_void) -> i32;
    fn CertAddCertificateContextToStore(
        h_cert_store: *mut c_void,
        p_cert_context: *const c_void,
        dw_add_disposition: u32,
        pp_store_context: *mut *const c_void,
    ) -> i32;
    fn CertDeleteCertificateFromStore(p_cert_context: *const c_void) -> i32;
    fn CertGetNameStringW(
        p_cert_context: *const c_void,
        dw_type: u32,
        dw_flags: u32,
        pv_type_para: *mut c_void,
        psz_name_string: *mut u16,
        cch_name_string: u32,
    ) -> u32;
    fn CertGetCertificateContextProperty(
        p_cert_context: *const c_void,
        dw_prop_id: u32,
        pv_data: *mut c_void,
        pcb_data: *mut u32,
    ) -> i32;
    fn CertVerifyTimeValidity(
        p_time_to_verify: *const c_void,
        p_cert_info: *const c_void,
    ) -> i32;
    fn CertStrToNameW(
        dw_cert_encoding_type: u32,
        psz_x500: *const u16,
        dw_str_type: u32,
        pv_reserved: *mut c_void,
        pb_encoded: *mut u8,
        pcb_encoded: *mut u32,
        ppsz_error: *mut *const u16,
    ) -> i32;
    fn CertCreateSelfSignCertificate(
        h_crypt_prov_or_ncrypt_key: usize,
        p_subject_issuer_blob: *mut CryptoApiBlob,
        dw_flags: u32,
        p_key_prov_info: *mut CryptKeyProvInfo,
        p_signature_algorithm: *mut CryptAlgorithmIdentifier,
        p_start_time: *mut SystemTime,
        p_end_time: *mut SystemTime,
        p_extensions: *mut CertExtensions,
    ) -> *const c_void;
    fn CryptEncodeObjectEx(
        dw_cert_encoding_type: u32,
        lpsz_struct_type: *const i8,
        pv_struct_info: *const c_void,
        dw_flags: u32,
        p_encode_para: *mut c_void,
        pv_encoded: *mut c_void,
        pcb_encoded: *mut u32,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn CryptAcquireContextW(
        ph_prov: *mut usize,
        sz_container: *const u16,
        sz_provider: *const u16,
        dw_prov_type: u32,
        dw_flags: u32,
    ) -> i32;
    fn CryptGenKey(
        h_prov: usize,
        algid: u32,
        dw_flags: u32,
        ph_key: *mut usize,
    ) -> i32;
    fn CryptDestroyKey(h_key: usize) -> i32;
    fn CryptReleaseContext(h_prov: usize, dw_flags: u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLastError() -> u32;
    fn GetSystemTime(lp_system_time: *mut SystemTime);
    fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const i8) -> *mut c_void;
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Gracefully ask a running `azpinyin-daemon` to flush `user_dict.tsv`, drop its tray icon, and exit.
pub fn graceful_stop_daemon() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("AzPinyinTrayHost"), PCWSTR::null()) {
            if !hwnd.0.is_null() {
                let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(TRAY_CMD_QUIT), LPARAM(0));
                for _ in 0..15 {
                    thread::sleep(Duration::from_millis(40));
                    if FindWindowW(w!("AzPinyinTrayHost"), PCWSTR::null()).is_err() {
                        break;
                    }
                }
            }
        }
    }
}

fn open_machine_store(name: &str) -> Result<*mut c_void, String> {
    let wname = to_wide(name);
    let h = unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
            0,
            CERT_SYSTEM_STORE_LOCAL_MACHINE,
            wname.as_ptr() as *const c_void,
        )
    };
    if h.is_null() {
        Err(format!(
            "CertOpenStore(LocalMachine\\{name}) failed: 0x{:08X}",
            unsafe { GetLastError() }
        ))
    } else {
        Ok(h)
    }
}

fn cert_simple_name(ctx: *const c_void) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe {
        CertGetNameStringW(
            ctx,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    };
    if n <= 1 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..(n as usize - 1)])
    }
}

fn cert_is_currently_valid(ctx: *const c_void) -> bool {
    // CERT_CONTEXT layout: dwCertEncodingType (u32), pbCertEncoded (*mut u8), cbCertEncoded (u32), pCertInfo (*const c_void)
    #[repr(C)]
    struct CertContextHeader {
        _encoding: u32,
        _encoded: *mut u8,
        _cb_encoded: u32,
        p_cert_info: *const c_void,
    }
    let hdr = unsafe { &*(ctx as *const CertContextHeader) };
    if hdr.p_cert_info.is_null() {
        return false;
    }
    unsafe { CertVerifyTimeValidity(ptr::null(), hdr.p_cert_info) == 0 }
}

fn find_existing_signing_cert(my_store: *mut c_void) -> Option<*const c_void> {
    let mut prev = ptr::null();
    loop {
        let cur = unsafe { CertEnumCertificatesInStore(my_store, prev) };
        if cur.is_null() {
            return None;
        }
        prev = cur;
        if cert_simple_name(cur) == CERT_COMMON_NAME && cert_is_currently_valid(cur) {
            let mut cb = 0u32;
            let has_key = unsafe {
                CertGetCertificateContextProperty(
                    cur,
                    CERT_KEY_PROV_INFO_PROP_ID,
                    ptr::null_mut(),
                    &mut cb,
                ) != 0
            };
            if has_key {
                let dup = unsafe { CertDuplicateCertificateContext(cur) };
                unsafe {
                    CertFreeCertificateContext(cur);
                }
                return Some(dup);
            }
        }
    }
}

fn create_local_codesign_cert(my_store: *mut c_void) -> Result<*const c_void, String> {
    let container_w = to_wide(KEY_CONTAINER_NAME);
    let prov_name_w = to_wide("Microsoft Enhanced RSA and AES Cryptographic Provider");

    // Recreate clean machine RSA-2048 signature key container
    let mut h_prov: usize = 0;
    unsafe {
        let _ = CryptAcquireContextW(
            &mut h_prov,
            container_w.as_ptr(),
            prov_name_w.as_ptr(),
            PROV_RSA_AES,
            CRYPT_DELETEKEYSET | CRYPT_MACHINE_KEYSET,
        );
    }
    h_prov = 0;
    let ok = unsafe {
        CryptAcquireContextW(
            &mut h_prov,
            container_w.as_ptr(),
            prov_name_w.as_ptr(),
            PROV_RSA_AES,
            CRYPT_NEWKEYSET | CRYPT_MACHINE_KEYSET,
        )
    };
    if ok == 0 {
        return Err(format!("CryptAcquireContextW failed: 0x{:08X}", unsafe {
            GetLastError()
        }));
    }

    let mut h_key: usize = 0;
    let key_ok = unsafe { CryptGenKey(h_prov, AT_SIGNATURE, (2048 << 16) | CRYPT_EXPORTABLE, &mut h_key) };
    if key_ok == 0 {
        let err = unsafe { GetLastError() };
        unsafe {
            CryptReleaseContext(h_prov, 0);
        }
        return Err(format!("CryptGenKey(RSA-2048) failed: 0x{err:08X}"));
    }
    unsafe {
        CryptDestroyKey(h_key);
    }

    // Encode X500 subject name
    let x500_w = to_wide(CERT_SUBJECT_X500);
    let mut cb_name = 0u32;
    let ok_sz = unsafe {
        CertStrToNameW(
            X509_ASN_ENCODING,
            x500_w.as_ptr(),
            CERT_X500_NAME_STR,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut cb_name,
            ptr::null_mut(),
        )
    };
    if ok_sz == 0 || cb_name == 0 {
        let err = unsafe { GetLastError() };
        unsafe {
            CryptReleaseContext(h_prov, 0);
        }
        return Err(format!("CertStrToNameW size failed: 0x{err:08X}"));
    }
    let mut name_buf = vec![0u8; cb_name as usize];
    let ok_name = unsafe {
        CertStrToNameW(
            X509_ASN_ENCODING,
            x500_w.as_ptr(),
            CERT_X500_NAME_STR,
            ptr::null_mut(),
            name_buf.as_mut_ptr(),
            &mut cb_name,
            ptr::null_mut(),
        )
    };
    if ok_name == 0 {
        let err = unsafe { GetLastError() };
        unsafe {
            CryptReleaseContext(h_prov, 0);
        }
        return Err(format!("CertStrToNameW failed: 0x{err:08X}"));
    }

    // Encode Code Signing EKU (1.3.6.1.5.5.7.3.3)
    let mut eku_oid_ptr = b"1.3.6.1.5.5.7.3.3\0".as_ptr() as *const i8;
    let enh_usage = CertEnhKeyUsage {
        c_usage_identifier: 1,
        rgpsz_usage_identifier: &mut eku_oid_ptr,
    };
    let mut pb_eku: *mut u8 = ptr::null_mut();
    let mut cb_eku = 0u32;
    let ok_eku = unsafe {
        CryptEncodeObjectEx(
            X509_ASN_ENCODING,
            X509_ENHANCED_KEY_USAGE,
            &enh_usage as *const _ as *const c_void,
            CRYPT_ENCODE_ALLOC_FLAG,
            ptr::null_mut(),
            &mut pb_eku as *mut _ as *mut c_void,
            &mut cb_eku,
        )
    };
    if ok_eku == 0 || pb_eku.is_null() {
        let err = unsafe { GetLastError() };
        unsafe {
            CryptReleaseContext(h_prov, 0);
        }
        return Err(format!("CryptEncodeObjectEx(EKU) failed: 0x{err:08X}"));
    }

    let mut ext = CertExtension {
        psz_obj_id: b"2.5.29.37\0".as_ptr() as *const i8,
        f_critical: 0,
        value: CryptoApiBlob {
            cb_data: cb_eku,
            pb_data: pb_eku,
        },
    };
    let mut exts = CertExtensions {
        c_extension: 1,
        rg_extension: &mut ext,
    };

    let mut start_time = SystemTime::default();
    unsafe {
        GetSystemTime(&mut start_time);
    }
    let mut end_time = start_time;
    end_time.year = end_time.year.saturating_add(10);
    if end_time.month == 2 && end_time.day == 29 {
        end_time.day = 28;
    }

    let mut subj_blob = CryptoApiBlob {
        cb_data: cb_name,
        pb_data: name_buf.as_mut_ptr(),
    };
    let mut kpi = CryptKeyProvInfo {
        pwsz_container_name: container_w.as_ptr(),
        pwsz_prov_name: prov_name_w.as_ptr(),
        dw_prov_type: PROV_RSA_AES,
        dw_flags: CRYPT_MACHINE_KEYSET,
        c_prov_param: 0,
        rg_prov_param: ptr::null_mut(),
        dw_key_spec: AT_SIGNATURE,
    };
    let mut sig_alg = CryptAlgorithmIdentifier {
        psz_obj_id: b"1.2.840.113549.1.1.11\0".as_ptr() as *const i8, // sha256RSA
        parameters: CryptoApiBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        },
    };

    let cert_ctx = unsafe {
        CertCreateSelfSignCertificate(
            h_prov,
            &mut subj_blob,
            0,
            &mut kpi,
            &mut sig_alg,
            &mut start_time,
            &mut end_time,
            &mut exts,
        )
    };
    let create_err = unsafe { GetLastError() };
    unsafe {
        LocalFree(pb_eku as *mut c_void);
        CryptReleaseContext(h_prov, 0);
    }
    if cert_ctx.is_null() {
        return Err(format!("CertCreateSelfSignCertificate failed: 0x{create_err:08X}"));
    }

    let mut stored_ctx: *const c_void = ptr::null();
    let add_ok = unsafe {
        CertAddCertificateContextToStore(
            my_store,
            cert_ctx,
            CERT_STORE_ADD_REPLACE_EXISTING,
            &mut stored_ctx,
        )
    };
    unsafe {
        CertFreeCertificateContext(cert_ctx);
    }
    if add_ok == 0 || stored_ctx.is_null() {
        return Err(format!(
            "CertAddCertificateContextToStore(My) failed: 0x{:08X}",
            unsafe { GetLastError() }
        ));
    }
    Ok(stored_ctx)
}

fn trust_cert_in_machine_stores(cert_ctx: *const c_void) -> Result<(), String> {
    for store_name in ["Root", "TrustedPublisher"] {
        let store = open_machine_store(store_name)?;
        let ok = unsafe {
            CertAddCertificateContextToStore(
                store,
                cert_ctx,
                CERT_STORE_ADD_REPLACE_EXISTING,
                ptr::null_mut(),
            )
        };
        let err = unsafe { GetLastError() };
        unsafe {
            CertCloseStore(store, 0);
        }
        if ok == 0 {
            return Err(format!(
                "CertAddCertificateContextToStore({store_name}) failed: 0x{err:08X}"
            ));
        }
    }
    Ok(())
}

fn sign_file_with_cert(
    signer_fn: SignerSignEx2Fn,
    free_fn: Option<SignerFreeSignerContextFn>,
    cert_ctx: *const c_void,
    path: &Path,
) -> Result<(), String> {
    let wpath = to_wide(&path.to_string_lossy());
    let mut index = 0u32;
    let mut file_info = SignerFileInfo {
        cb_size: std::mem::size_of::<SignerFileInfo>() as u32,
        pwsz_file_name: wpath.as_ptr(),
        h_file: ptr::null_mut(),
    };
    let mut subject_info = SignerSubjectInfo {
        cb_size: std::mem::size_of::<SignerSubjectInfo>() as u32,
        pdw_index: &mut index,
        dw_subject_choice: SIGNER_SUBJECT_FILE,
        p_signer_file_info: &mut file_info,
    };
    let mut store_info = SignerCertStoreInfo {
        cb_size: std::mem::size_of::<SignerCertStoreInfo>() as u32,
        p_signing_cert: cert_ctx,
        dw_cert_policy: SIGNER_CERT_POLICY_STORE,
        h_cert_store: ptr::null_mut(),
    };
    let mut signer_cert = SignerCert {
        cb_size: std::mem::size_of::<SignerCert>() as u32,
        dw_cert_choice: SIGNER_CERT_STORE,
        p_cert_store_info: &mut store_info,
        hwnd: ptr::null_mut(),
    };
    let mut sig_info = SignerSignatureInfo {
        cb_size: std::mem::size_of::<SignerSignatureInfo>() as u32,
        algid_hash: CALG_SHA_256,
        dw_attr_choice: SIGNER_NO_ATTR,
        p_attr_authcode: ptr::null_mut(),
        ps_authenticated: ptr::null_mut(),
        ps_unauthenticated: ptr::null_mut(),
    };
    let mut signer_ctx: *mut c_void = ptr::null_mut();
    let hr = unsafe {
        signer_fn(
            0,
            &mut subject_info,
            &mut signer_cert,
            &mut sig_info,
            ptr::null_mut(),
            0,
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut signer_ctx,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if !signer_ctx.is_null() {
        if let Some(f) = free_fn {
            unsafe {
                f(signer_ctx);
            }
        }
    }
    if hr < 0 {
        return Err(format!(
            "SignerSignEx2({}) failed: HRESULT 0x{:08X}",
            path.display(),
            hr as u32
        ));
    }
    Ok(())
}

/// Ensure a trusted local Code Signing certificate exists and Authenticode-sign all provided PE files.
pub fn setup_sign_files(files: &[String]) -> Result<(), String> {
    if files.is_empty() {
        return Err("no files specified for --setup-sign".to_string());
    }
    let dll_w = to_wide("mssign32.dll");
    let hmod = unsafe { LoadLibraryW(dll_w.as_ptr()) };
    if hmod.is_null() {
        return Err(format!("LoadLibraryW(mssign32.dll) failed: 0x{:08X}", unsafe {
            GetLastError()
        }));
    }
    let sign_ptr = unsafe { GetProcAddress(hmod, b"SignerSignEx2\0".as_ptr() as *const i8) };
    if sign_ptr.is_null() {
        unsafe {
            FreeLibrary(hmod);
        }
        return Err("GetProcAddress(SignerSignEx2) returned null".to_string());
    }
    let free_ptr = unsafe {
        GetProcAddress(
            hmod,
            b"SignerFreeSignerContext\0".as_ptr() as *const i8,
        )
    };
    let signer_fn: SignerSignEx2Fn = unsafe { std::mem::transmute(sign_ptr) };
    let free_fn: Option<SignerFreeSignerContextFn> = if free_ptr.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute(free_ptr) })
    };

    let result = (|| -> Result<(), String> {
        let my_store = open_machine_store("My")?;
        let cert_res = match find_existing_signing_cert(my_store) {
            Some(c) => Ok(c),
            None => create_local_codesign_cert(my_store),
        };
        let cert_ctx = match cert_res {
            Ok(c) => c,
            Err(e) => {
                unsafe {
                    CertCloseStore(my_store, 0);
                }
                return Err(e);
            }
        };

        let res = (|| -> Result<(), String> {
            trust_cert_in_machine_stores(cert_ctx)?;
            for f in files {
                let p = Path::new(f);
                if p.exists() {
                    sign_file_with_cert(signer_fn, free_fn, cert_ctx, p)?;
                }
            }
            Ok(())
        })();

        unsafe {
            CertFreeCertificateContext(cert_ctx);
            CertCloseStore(my_store, 0);
        }
        res
    })();

    unsafe {
        FreeLibrary(hmod);
    }
    result
}

/// Remove the local self-signed Code Signing certificate from Root, TrustedPublisher, My, and its key container.
pub fn cleanup_local_certs() {
    for store_name in ["Root", "TrustedPublisher", "My"] {
        let Ok(store) = open_machine_store(store_name) else {
            continue;
        };
        loop {
            let mut found = ptr::null();
            let mut prev = ptr::null();
            loop {
                let cur = unsafe { CertEnumCertificatesInStore(store, prev) };
                if cur.is_null() {
                    break;
                }
                prev = cur;
                if cert_simple_name(cur) == CERT_COMMON_NAME {
                    found = unsafe { CertDuplicateCertificateContext(cur) };
                    unsafe {
                        CertFreeCertificateContext(cur);
                    }
                    break;
                }
            }
            if found.is_null() {
                break;
            }
            // CertDeleteCertificateFromStore always frees `found`
            if unsafe { CertDeleteCertificateFromStore(found) } == 0 {
                break;
            }
        }
        unsafe {
            CertCloseStore(store, 0);
        }
    }

    let container_w = to_wide(KEY_CONTAINER_NAME);
    let prov_name_w = to_wide("Microsoft Enhanced RSA and AES Cryptographic Provider");
    let mut h_prov: usize = 0;
    unsafe {
        let _ = CryptAcquireContextW(
            &mut h_prov,
            container_w.as_ptr(),
            prov_name_w.as_ptr(),
            PROV_RSA_AES,
            CRYPT_DELETEKEYSET | CRYPT_MACHINE_KEYSET,
        );
    }
}
