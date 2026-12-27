#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, LoadIconW, LoadImageW,
    RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu, HICON,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};

const ICON_APP_BRAND: usize = 101;

const TRAY_CLASS: PCWSTR = w!("AzPinyinTrayHost");
const WM_TRAYICON: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

const CMD_OPEN_SETTINGS: usize = 2001;
const CMD_TOGGLE_LANG: usize = 2002;
const CMD_TOGGLE_TRAD: usize = 2003;
const CMD_TOGGLE_PUNCT: usize = 2004;
const CMD_TOGGLE_FULLWIDTH: usize = 2005;
const CMD_THEME_DARK: usize = 2010;
const CMD_THEME_LIGHT: usize = 2011;
const CMD_THEME_TOKYO: usize = 2012;
const CMD_THEME_CATPPUCCIN: usize = 2013;
const CMD_RELOAD: usize = 2020;
const CMD_QUIT: usize = 2099;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayStatus {
    pub chinese: bool,
    pub chinese_punct: bool,
    pub traditional: bool,
    pub full_width: bool,
    pub theme_preset: String,
}

impl Default for TrayStatus {
    fn default() -> Self {
        Self {
            chinese: true,
            chinese_punct: false,
            traditional: false,
            full_width: false,
            theme_preset: "fluent_dark".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    OpenSettings,
    ToggleLanguage,
    ToggleTraditional,
    TogglePunctuation,
    ToggleFullWidth,
    SetThemePreset(&'static str),
    ReloadConfig,
    Quit,
}

struct TrayState {
    status: TrayStatus,
    pending: Vec<TrayAction>,
}

pub struct SystemTray {
    hwnd: HWND,
    hicon: HICON,
    owns_icon: bool,
    state_ptr: *mut TrayState,
}

impl SystemTray {
    pub fn new(initial_status: TrayStatus) -> windows::core::Result<Self> {
        let hinst = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: TRAY_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                TRAY_CLASS,
                w!("azpinyin tray"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )?
        };

        let tip_text = format_tooltip(&initial_status);
        let state_ptr = Box::into_raw(Box::new(TrayState {
            status: initial_status,
            pending: Vec::new(),
        }));
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                state_ptr as isize,
            );
        }

        let cx = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let cy = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
        let (hicon, owns_icon) = match unsafe {
            LoadImageW(
                Some(hinst.into()),
                PCWSTR(ICON_APP_BRAND as *const u16),
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            )
        } {
            Ok(h) => (HICON(h.0), true),
            Err(_) => (unsafe { LoadIconW(None, IDI_APPLICATION)? }, false),
        };

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: hicon,
            ..Default::default()
        };
        write_wide_tip(&mut nid.szTip, &tip_text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }

        Ok(Self {
            hwnd,
            hicon,
            owns_icon,
            state_ptr,
        })
    }

    pub fn update_status(&mut self, status: TrayStatus) {
        let changed = unsafe {
            let st = &mut *self.state_ptr;
            if st.status == status {
                false
            } else {
                st.status = status;
                true
            }
        };
        if changed {
            let tip_text = unsafe { format_tooltip(&(*self.state_ptr).status) };
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_ID,
                uFlags: NIF_TIP,
                ..Default::default()
            };
            write_wide_tip(&mut nid.szTip, &tip_text);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }

    pub fn drain_actions(&mut self) -> Vec<TrayAction> {
        unsafe { std::mem::take(&mut (*self.state_ptr).pending) }
    }
}

impl Drop for SystemTray {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            if self.owns_icon && !self.hicon.is_invalid() {
                let _ = DestroyIcon(self.hicon);
            }
            SetWindowLongPtrW(
                self.hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                0,
            );
            let _ = DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.state_ptr));
        }
    }
}

fn format_tooltip(st: &TrayStatus) -> String {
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
    format!("{line1}\n左键切换中/英 · 右键打开输入法选项")
}

fn write_wide_tip(dst: &mut [u16], text: &str) {
    dst.fill(0);
    let max_chars = dst.len().saturating_sub(1);
    for (slot, ch) in dst.iter_mut().zip(OsStr::new(text).encode_wide().take(max_chars)) {
        *slot = ch;
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe {
        GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA)
            as *mut TrayState
    };
    match msg {
        WM_TRAYICON if !ptr.is_null() => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP {
                let status = unsafe { (*ptr).status.clone() };
                show_context_menu(hwnd, &status);
            } else if event == WM_LBUTTONUP {
                unsafe { (*ptr).pending.push(TrayAction::ToggleLanguage) };
            } else if event == WM_LBUTTONDBLCLK {
                unsafe { (*ptr).pending.push(TrayAction::OpenSettings) };
            }
            LRESULT(0)
        }
        WM_COMMAND if !ptr.is_null() => {
            let cmd = wparam.0 & 0xFFFF;
            let action = match cmd {
                CMD_OPEN_SETTINGS => Some(TrayAction::OpenSettings),
                CMD_TOGGLE_LANG => Some(TrayAction::ToggleLanguage),
                CMD_TOGGLE_TRAD => Some(TrayAction::ToggleTraditional),
                CMD_TOGGLE_PUNCT => Some(TrayAction::TogglePunctuation),
                CMD_TOGGLE_FULLWIDTH => Some(TrayAction::ToggleFullWidth),
                CMD_THEME_DARK => Some(TrayAction::SetThemePreset("fluent_dark")),
                CMD_THEME_LIGHT => Some(TrayAction::SetThemePreset("fluent_light")),
                CMD_THEME_TOKYO => Some(TrayAction::SetThemePreset("tokyo_night")),
                CMD_THEME_CATPPUCCIN => Some(TrayAction::SetThemePreset("catppuccin_latte")),
                CMD_RELOAD => Some(TrayAction::ReloadConfig),
                CMD_QUIT => Some(TrayAction::Quit),
                _ => None,
            };
            if let Some(a) = action {
                unsafe { (*ptr).pending.push(a) };
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn show_context_menu(hwnd: HWND, st: &TrayStatus) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let chk = |on: bool| MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED };

        let _ = AppendMenuW(menu, chk(st.chinese), CMD_TOGGLE_LANG, w!("中文模式 (Ctrl+Space)"));
        let _ = AppendMenuW(
            menu,
            chk(st.traditional),
            CMD_TOGGLE_TRAD,
            w!("繁体中文 (Ctrl+Shift+F)"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.chinese_punct),
            CMD_TOGGLE_PUNCT,
            w!("中文标点 (Ctrl+.)"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.full_width),
            CMD_TOGGLE_FULLWIDTH,
            w!("全角字符 (Shift+Space)"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            chk(st.theme_preset == "fluent_dark"),
            CMD_THEME_DARK,
            w!("主题：Fluent Dark"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.theme_preset == "fluent_light"),
            CMD_THEME_LIGHT,
            w!("主题：Fluent Light"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.theme_preset == "tokyo_night"),
            CMD_THEME_TOKYO,
            w!("主题：Tokyo Night"),
        );
        let _ = AppendMenuW(
            menu,
            chk(st.theme_preset == "catppuccin_latte"),
            CMD_THEME_CATPPUCCIN,
            w!("主题：Catppuccin Latte"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS, w!("打开设置中心..."));
        let _ = AppendMenuW(menu, MF_STRING, CMD_RELOAD, w!("重新加载配置"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("退出 azpinyin"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}
