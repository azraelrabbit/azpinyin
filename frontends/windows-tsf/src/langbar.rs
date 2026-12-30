use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use azpinyin_proto::{DaemonRequest, DaemonResponse};
use windows::core::{w, BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::{
    E_INVALIDARG, E_NOTIMPL, HINSTANCE, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::TextServices::{
    ITfLangBarItemButton, ITfLangBarItemButton_Impl, ITfLangBarItemSink, ITfLangBarItem_Impl,
    ITfMenu, ITfSource, ITfSource_Impl, TfLBIClick, GUID_LBI_INPUTMODE, TF_LANGBARITEMINFO,
    TF_LBI_CLK_LEFT, TF_LBI_CLK_RIGHT, TF_LBI_ICON, TF_LBI_STYLE_BTN_BUTTON,
    TF_LBI_STYLE_SHOWNINTRAY, TF_LBI_STYLE_SHOWNINTRAYONLY, TF_LBI_TEXT, TF_LBI_TOOLTIP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, BringWindowToTop, CreatePopupMenu, CreateWindowExW,
    DestroyMenu, DestroyWindow, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowThreadProcessId, LoadImageW, PostMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, TrackPopupMenuEx, ASFW_ANY, HICON, HWND_TOPMOST, IMAGE_ICON, LR_DEFAULTCOLOR,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SM_CXSMICON, SM_CYSMICON, SWP_SHOWWINDOW,
    SW_HIDE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_NULL, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::{implement, Interface, Ref, BOOL};

use crate::pipe_client::PipeClient;
use crate::{CLSID_AZPINYIN_TSF, DLL_INSTANCE};

const ICON_MODE_ZH_DARK: usize = 102;
const ICON_MODE_ZH_LIGHT: usize = 103;
const ICON_MODE_TRAD_DARK: usize = 104;
const ICON_MODE_TRAD_LIGHT: usize = 105;
const ICON_MODE_EN_DARK: usize = 106;
const ICON_MODE_EN_LIGHT: usize = 107;

const MENU_TOGGLE_LANG: u32 = 1;
const MENU_TOGGLE_TRAD: u32 = 2;
const MENU_TOGGLE_PUNCT: u32 = 3;
const MENU_TOGGLE_FULLWIDTH: u32 = 4;
const MENU_OPEN_SETTINGS: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeStatus {
    pub chinese: bool,
    pub chinese_punct: bool,
    pub traditional: bool,
    pub full_width: bool,
}

impl Default for ModeStatus {
    fn default() -> Self {
        Self {
            chinese: true,
            chinese_punct: false,
            traditional: false,
            full_width: false,
        }
    }
}

pub struct LangBarShared {
    status: ModeStatus,
    sinks: Vec<(u32, ITfLangBarItemSink)>,
    next_cookie: u32,
}

impl LangBarShared {
    pub fn new() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            status: ModeStatus::default(),
            sinks: Vec::new(),
            next_cookie: 1,
        }))
    }

    pub fn update_status(&mut self, next: ModeStatus) -> Vec<ITfLangBarItemSink> {
        if self.status == next {
            return Vec::new();
        }
        self.status = next;
        self.sinks.iter().map(|(_, s)| s.clone()).collect()
    }

    pub fn all_sinks(&self) -> Vec<ITfLangBarItemSink> {
        self.sinks.iter().map(|(_, s)| s.clone()).collect()
    }
}

pub fn notify_langbar_sinks(sinks: &[ITfLangBarItemSink]) {
    for sink in sinks {
        let _ = unsafe { sink.OnUpdate(TF_LBI_ICON | TF_LBI_TOOLTIP | TF_LBI_TEXT) };
    }
}

/// Native Windows 11 Taskbar Input Mode button (`GUID_LBI_INPUTMODE`).
/// Renders a crisp monochrome `中` / `繁` / `英` button directly in the system taskbar next to our
/// branded `拼` profile icon, matching Windows 11 Light/Dark theme, with:
/// - Left-click: toggle Chinese / English directly
/// - Right-click: clean IME options menu (no bloat/ads)
/// - Hover: clean 2-line tooltip ("中文模式\n右键单击以打开输入法选项")
#[implement(ITfLangBarItemButton, ITfSource)]
pub struct AzPinyinLangBarButton {
    shared: Rc<RefCell<LangBarShared>>,
}

impl AzPinyinLangBarButton {
    pub fn new(shared: Rc<RefCell<LangBarShared>>) -> Self {
        Self { shared }
    }
}

impl ITfLangBarItem_Impl for AzPinyinLangBarButton_Impl {
    fn GetInfo(&self, pinfo: *mut TF_LANGBARITEMINFO) -> windows_core::Result<()> {
        if pinfo.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut info = TF_LANGBARITEMINFO {
            clsidService: CLSID_AZPINYIN_TSF,
            guidItem: GUID_LBI_INPUTMODE,
            dwStyle: TF_LBI_STYLE_BTN_BUTTON
                | TF_LBI_STYLE_SHOWNINTRAY
                | TF_LBI_STYLE_SHOWNINTRAYONLY,
            ulSort: 0,
            szDescription: [0u16; 32],
        };
        let desc: Vec<u16> = OsStr::new("azpinyin 输入模式").encode_wide().collect();
        let copy_len = desc.len().min(info.szDescription.len() - 1);
        info.szDescription[..copy_len].copy_from_slice(&desc[..copy_len]);
        unsafe {
            *pinfo = info;
        }
        Ok(())
    }

    fn GetStatus(&self) -> windows_core::Result<u32> {
        Ok(0)
    }

    fn Show(&self, _fshow: BOOL) -> windows_core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetTooltipString(&self) -> windows_core::Result<BSTR> {
        let st = self.shared.borrow().status;
        let mut line1 = if !st.chinese {
            "英文模式".to_string()
        } else if st.traditional {
            "繁体中文模式".to_string()
        } else {
            "中文模式".to_string()
        };
        let mut extras = Vec::new();
        if st.chinese && st.chinese_punct {
            extras.push("中文标点");
        }
        if st.full_width {
            extras.push("全角");
        }
        if !extras.is_empty() {
            line1.push('（');
            line1.push_str(&extras.join(" · "));
            line1.push('）');
        }
        Ok(BSTR::from(format!("{line1}\n右键单击以打开输入法选项")))
    }
}

impl ITfLangBarItemButton_Impl for AzPinyinLangBarButton_Impl {
    fn OnClick(
        &self,
        click: TfLBIClick,
        pt: &POINT,
        _prcarea: *const RECT,
    ) -> windows_core::Result<()> {
        let mut pipe = PipeClient::new();
        if click == TF_LBI_CLK_LEFT {
            let _ = pipe.send(&DaemonRequest::ToggleLanguage);
            if let Some(next) = fetch_daemon_status(&mut pipe) {
                let sinks = self.shared.borrow_mut().update_status(next);
                notify_langbar_sinks(&sinks);
            }
        } else if click == TF_LBI_CLK_RIGHT {
            let eff_pt = if pt.x != 0 || pt.y != 0 {
                *pt
            } else {
                let mut cur = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur) };
                cur
            };
            // Grant foreground rights and delegate to azpinyin-daemon (unified uiAccess host)
            // so right-click works reliably even when no app window has focus or host is sandboxed.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            if pipe
                .send(&DaemonRequest::ShowTrayMenu {
                    x: eff_pt.x,
                    y: eff_pt.y,
                })
                .is_some()
            {
                return Ok(());
            }
            // Fallback if daemon is offline
            let st = self.shared.borrow().status;
            let cmd = show_taskbar_options_menu(eff_pt, st);
            let req = match cmd {
                MENU_TOGGLE_LANG => Some(DaemonRequest::ToggleLanguage),
                MENU_TOGGLE_TRAD => Some(DaemonRequest::ToggleTraditional),
                MENU_TOGGLE_PUNCT => Some(DaemonRequest::TogglePunctuation),
                MENU_TOGGLE_FULLWIDTH => Some(DaemonRequest::ToggleFullWidth),
                MENU_OPEN_SETTINGS => Some(DaemonRequest::OpenSettings),
                _ => None,
            };
            if let Some(r) = req {
                let _ = pipe.send(&r);
                if let Some(next) = fetch_daemon_status(&mut pipe) {
                    let sinks = self.shared.borrow_mut().update_status(next);
                    notify_langbar_sinks(&sinks);
                }
            }
        }
        Ok(())
    }

    fn InitMenu(&self, _pmenu: Ref<'_, ITfMenu>) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnMenuSelect(&self, _wid: u32) -> windows_core::Result<()> {
        Ok(())
    }

    fn GetIcon(&self) -> windows_core::Result<HICON> {
        let st = self.shared.borrow().status;
        let light_bar = is_windows_light_taskbar();
        let res_id = match (st.chinese, st.traditional, light_bar) {
            (false, _, true) => ICON_MODE_EN_DARK,
            (false, _, false) => ICON_MODE_EN_LIGHT,
            (true, true, true) => ICON_MODE_TRAD_DARK,
            (true, true, false) => ICON_MODE_TRAD_LIGHT,
            (true, false, true) => ICON_MODE_ZH_DARK,
            (true, false, false) => ICON_MODE_ZH_LIGHT,
        };
        let raw_inst = DLL_INSTANCE.load(Ordering::SeqCst);
        let hinst = HINSTANCE(raw_inst as *mut _);
        let cx = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let cy = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
        // Do NOT pass LR_SHARED: TSF shell takes ownership and calls DestroyIcon on the returned HICON.
        let handle = unsafe {
            LoadImageW(
                Some(hinst),
                PCWSTR(res_id as *const u16),
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            )?
        };
        Ok(HICON(handle.0))
    }

    fn GetText(&self) -> windows_core::Result<BSTR> {
        let st = self.shared.borrow().status;
        let txt = if !st.chinese {
            "英"
        } else if st.traditional {
            "繁"
        } else {
            "中"
        };
        Ok(BSTR::from(txt))
    }
}

impl ITfSource_Impl for AzPinyinLangBarButton_Impl {
    fn AdviseSink(
        &self,
        riid: *const GUID,
        punk: Ref<'_, windows_core::IUnknown>,
    ) -> windows_core::Result<u32> {
        if riid.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let guid = unsafe { *riid };
        if guid != ITfLangBarItemSink::IID {
            return Err(E_INVALIDARG.into());
        }
        let Some(unk) = punk.as_ref() else {
            return Err(E_INVALIDARG.into());
        };
        let sink: ITfLangBarItemSink = unk.cast()?;
        let mut shared = self.shared.borrow_mut();
        let cookie = shared.next_cookie;
        shared.next_cookie = shared.next_cookie.wrapping_add(1).max(1);
        shared.sinks.push((cookie, sink));
        Ok(cookie)
    }

    fn UnadviseSink(&self, dwcookie: u32) -> windows_core::Result<()> {
        let mut shared = self.shared.borrow_mut();
        shared.sinks.retain(|(c, _)| *c != dwcookie);
        Ok(())
    }
}

pub fn fetch_daemon_status(pipe: &mut PipeClient) -> Option<ModeStatus> {
    parse_status_resp(pipe.send(&DaemonRequest::GetStatus))
}

pub fn fetch_daemon_status_fast(pipe: &mut PipeClient) -> Option<ModeStatus> {
    parse_status_resp(pipe.send_fast(&DaemonRequest::GetStatus))
}

fn parse_status_resp(resp: Option<DaemonResponse>) -> Option<ModeStatus> {
    match resp {
        Some(DaemonResponse::Status {
            chinese,
            chinese_punct,
            traditional,
            full_width,
        }) => Some(ModeStatus {
            chinese,
            chinese_punct,
            traditional,
            full_width,
        }),
        _ => None,
    }
}

fn is_windows_light_taskbar() -> bool {
    let mut hkey = HKEY::default();
    let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey) }.is_err() {
        return false;
    }
    let mut val: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let mut ty = REG_VALUE_TYPE::default();
    let ok = unsafe {
        RegQueryValueExW(
            hkey,
            w!("SystemUsesLightTheme"),
            None,
            Some(&mut ty),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut len),
        )
    }
    .is_ok();
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    ok && val != 0
}

fn show_taskbar_options_menu(pt: POINT, st: ModeStatus) -> u32 {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let chk = |on: bool| MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(
            menu,
            chk(st.chinese),
            MENU_TOGGLE_LANG as usize,
            w!("中文模式 (Ctrl+Space)"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.traditional),
            MENU_TOGGLE_TRAD as usize,
            w!("繁体中文 (Ctrl+Shift+F)"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.chinese_punct),
            MENU_TOGGLE_PUNCT as usize,
            w!("中文标点 (Ctrl+.)"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.full_width),
            MENU_TOGGLE_FULLWIDTH as usize,
            w!("全角字符 (Shift+Space)"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_OPEN_SETTINGS as usize,
            w!("打开设置中心..."),
        );

        let Ok(owner) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        ) else {
            let _ = DestroyMenu(menu);
            return 0;
        };
        let _ = SetWindowPos(owner, Some(HWND_TOPMOST), pt.x, pt.y, 0, 0, SWP_SHOWWINDOW);
        if !SetForegroundWindow(owner).as_bool() || GetForegroundWindow() != owner {
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.0.is_null() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            if fg_tid != 0 && fg_tid != cur_tid {
                let attached = AttachThreadInput(cur_tid, fg_tid, true).as_bool();
                let _ = BringWindowToTop(owner);
                let _ = SetForegroundWindow(owner);
                if attached {
                    let _ = AttachThreadInput(cur_tid, fg_tid, false);
                }
            } else {
                let _ = BringWindowToTop(owner);
                let _ = SetForegroundWindow(owner);
            }
        }
        let chosen = TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY).0,
            pt.x,
            pt.y,
            owner,
            None,
        );
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = ShowWindow(owner, SW_HIDE);
        let _ = DestroyWindow(owner);
        let _ = DestroyMenu(menu);
        chosen.0 as u32
    }
}
