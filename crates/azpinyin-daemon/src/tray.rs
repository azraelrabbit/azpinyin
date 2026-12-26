#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, GetWindowLongPtrW, LoadIconW, RegisterClassExW, SetForegroundWindow,
    SetWindowLongPtrW, TrackPopupMenu, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, WM_APP, WM_COMMAND, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};

const TRAY_CLASS: PCWSTR = w!("AzPinyinTrayHost");
const WM_TRAYICON: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

const CMD_OPEN_SETTINGS: usize = 2001;
const CMD_THEME_DARK: usize = 2010;
const CMD_THEME_LIGHT: usize = 2011;
const CMD_THEME_TOKYO: usize = 2012;
const CMD_THEME_CATPPUCCIN: usize = 2013;
const CMD_RELOAD: usize = 2020;
const CMD_QUIT: usize = 2099;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    OpenSettings,
    SetThemePreset(&'static str),
    ReloadConfig,
    Quit,
}

struct TrayState {
    pending: Vec<TrayAction>,
}

pub struct SystemTray {
    hwnd: HWND,
    state_ptr: *mut TrayState,
}

impl SystemTray {
    pub fn new() -> windows::core::Result<Self> {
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

        let state_ptr = Box::into_raw(Box::new(TrayState {
            pending: Vec::new(),
        }));
        unsafe {
            SetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA, state_ptr as isize);
        }

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: unsafe { LoadIconW(None, IDI_APPLICATION)? },
            ..Default::default()
        };
        let tip: Vec<u16> = OsStr::new("azpinyin 中文拼音").encode_wide().collect();
        for (dst, &src) in nid.szTip.iter_mut().zip(tip.iter()) {
            *dst = src;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }

        Ok(Self { hwnd, state_ptr })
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
            SetWindowLongPtrW(self.hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.state_ptr));
        }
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
                show_context_menu(hwnd);
            } else if event == WM_LBUTTONDBLCLK {
                unsafe { (*ptr).pending.push(TrayAction::OpenSettings) };
            }
            LRESULT(0)
        }
        WM_COMMAND if !ptr.is_null() => {
            let cmd = wparam.0 & 0xFFFF;
            let action = match cmd {
                CMD_OPEN_SETTINGS => Some(TrayAction::OpenSettings),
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

fn show_context_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS, w!("打开设置中心..."));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_THEME_DARK, w!("主题：Fluent Dark"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_THEME_LIGHT, w!("主题：Fluent Light"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_THEME_TOKYO, w!("主题：Tokyo Night"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_THEME_CATPPUCCIN, w!("主题：Catppuccin Latte"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_RELOAD, w!("重新加载配置"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("退出 azpinyin"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}
