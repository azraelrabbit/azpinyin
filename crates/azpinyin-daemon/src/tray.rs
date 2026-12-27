#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowThreadProcessId, LoadIconW, LoadImageW, PostMessageW,
    RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenuEx, GWLP_USERDATA, HICON, HWND_TOPMOST,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, SM_CXSMICON, SM_CYSMICON, SWP_SHOWWINDOW, SW_HIDE, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND,
    WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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
    hicon: HICON,
    taskbar_created_msg: u32,
    menu_open: bool,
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
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                TRAY_CLASS,
                w!("azpinyin tray"),
                WS_POPUP,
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

        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let tip_text = format_tooltip(&initial_status);
        let state_ptr = Box::into_raw(Box::new(TrayState {
            status: initial_status,
            pending: Vec::new(),
            hicon,
            taskbar_created_msg,
            menu_open: false,
        }));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        }

        add_tray_icon(hwnd, hicon, &tip_text);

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

    /// Show the unified tray context menu at the requested screen coordinates (or cursor pos if `(0, 0)`).
    /// Works reliably even when no application window has input focus (e.g. Desktop/Taskbar focused).
    pub fn show_menu_at(&mut self, x: i32, y: i32) {
        let (pt_x, pt_y) = if x != 0 || y != 0 {
            (x, y)
        } else {
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            (pt.x, pt.y)
        };
        show_context_menu_at(self.hwnd, self.state_ptr, pt_x, pt_y);
    }
}

fn add_tray_icon(hwnd: HWND, hicon: HICON, tip_text: &str) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAYICON,
        hIcon: hicon,
        ..Default::default()
    };
    write_wide_tip(&mut nid.szTip, tip_text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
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
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayState };
    if !ptr.is_null() {
        let tb_msg = unsafe { (*ptr).taskbar_created_msg };
        if tb_msg != 0 && msg == tb_msg {
            let (hicon, tip) = unsafe { ((*ptr).hicon, format_tooltip(&(*ptr).status)) };
            add_tray_icon(hwnd, hicon, &tip);
            return LRESULT(0);
        }
    }
    match msg {
        WM_TRAYICON if !ptr.is_null() => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                show_context_menu_at(hwnd, ptr, pt.x, pt.y);
            } else if event == WM_LBUTTONUP {
                unsafe { (*ptr).pending.push(TrayAction::ToggleLanguage) };
            } else if event == WM_LBUTTONDBLCLK {
                unsafe { (*ptr).pending.push(TrayAction::OpenSettings) };
            }
            LRESULT(0)
        }
        WM_COMMAND if !ptr.is_null() => {
            if let Some(a) = command_id_to_action(wparam.0 & 0xFFFF) {
                unsafe { (*ptr).pending.push(a) };
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn command_id_to_action(cmd: usize) -> Option<TrayAction> {
    match cmd {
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
    }
}

/// Reliably activate our 0x0 topmost tool window even when no app has input focus
/// (e.g. Desktop / Taskbar focused, or triggered cross-process from TSF `OnClick`).
fn force_foreground_for_menu(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_SHOWWINDOW);
        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            return;
        }
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        if fg_tid != 0 && fg_tid != cur_tid {
            let attached = AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            if attached {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
        } else {
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn show_context_menu_at(hwnd: HWND, state_ptr: *mut TrayState, x: i32, y: i32) {
    if state_ptr.is_null() {
        return;
    }
    unsafe {
        if (*state_ptr).menu_open {
            return;
        }
        (*state_ptr).menu_open = true;
    }
    let st = unsafe { (*state_ptr).status.clone() };
    let chosen_cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            (*state_ptr).menu_open = false;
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

        force_foreground_for_menu(hwnd, x, y);
        let chosen = TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY).0,
            x,
            y,
            hwnd,
            None,
        );
        // Microsoft KB Q135788: post WM_NULL after TrackPopupMenu so subsequent right-clicks always open cleanly
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    unsafe {
        (*state_ptr).menu_open = false;
        if let Some(a) = command_id_to_action(chosen_cmd) {
            (*state_ptr).pending.push(a);
        }
    }
}
