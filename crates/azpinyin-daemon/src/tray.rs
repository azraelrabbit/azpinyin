#![cfg(windows)]

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
    PostMessageW, RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TrackPopupMenuEx, GWLP_USERDATA, HWND_TOPMOST, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, SWP_SHOWWINDOW, SW_HIDE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_COMMAND, WM_NULL, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const TRAY_CLASS: PCWSTR = w!("AzPinyinTrayHost");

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
    menu_open: bool,
}

/// Hidden Win32 popup menu host for the native Windows TSF taskbar input-mode button (`中`/`繁`/`英`).
/// Does NOT add a redundant `Shell_NotifyIconW` notification-area icon because the Windows TSF
/// language bar already provides both the `中`/`英` mode button (left-click toggle, right-click menu)
/// and the `拼` input-method profile icon.
pub struct SystemTray {
    hwnd: HWND,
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
                w!("azpinyin menu host"),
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

        let state_ptr = Box::into_raw(Box::new(TrayState {
            status: initial_status,
            pending: Vec::new(),
            menu_open: false,
        }));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        }

        Ok(Self { hwnd, state_ptr })
    }

    pub fn update_status(&mut self, status: TrayStatus) {
        unsafe {
            let st = &mut *self.state_ptr;
            if st.status != status {
                st.status = status;
            }
        }
    }

    pub fn drain_actions(&mut self) -> Vec<TrayAction> {
        unsafe { std::mem::take(&mut (*self.state_ptr).pending) }
    }

    /// Show the unified context menu at the requested screen coordinates (or cursor pos if `(0, 0)`).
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

impl Drop for SystemTray {
    fn drop(&mut self) {
        unsafe {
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

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayState };
    match msg {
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
