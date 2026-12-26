#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::path::{Path, PathBuf};

use azpinyin_config::{AppConfig, Theme};
use azpinyin_core::{LanguageMode, PunctuationMode, StateScope};
use azpinyin_lm::UserDict;
use azpinyin_proto::{send_ipc_request, DaemonRequest};

#[cfg(windows)]
const INDEX_HTML: &str = include_str!("ui.html");

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut config_path = resolve_config_path();
    let mut bridge_mode = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" if i + 1 < args.len() => {
                i += 1;
                config_path = PathBuf::from(&args[i]);
            }
            "--bridge" => {
                bridge_mode = true;
            }
            "--reset" => {
                let cfg = AppConfig::default();
                cfg.save(&config_path).expect("save default config");
                let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                println!("Reset config at {}", config_path.display());
                return;
            }
            _ => {}
        }
        i += 1;
    }

    if bridge_mode {
        run_stdio_bridge(&config_path);
        return;
    }

    #[cfg(windows)]
    {
        if let Err(e) = win_webview2::run_webview2_settings(config_path) {
            eprintln!("Failed to open WebView2 settings window: {e}");
        }
    }

    #[cfg(not(windows))]
    {
        let cfg = AppConfig::load_or_default(&config_path);
        let _ = cfg.save(&config_path);
        println!("Config ready at: {}", config_path.display());
    }
}

/// Persistent line-oriented stdio bridge used by the native macOS WKWebView settings app.
/// Newlines/CR/backslashes inside payloads (e.g. `SAVE:<toml>` or `IMPORT_USER_DICT:<tsv>`)
/// are escaped as `\n`, `\r`, `\\` on the wire.
fn run_stdio_bridge(config_path: &Path) {
    use std::io::{self, BufRead, Write};

    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let req = bridge_unesc(&line);
        let reply = handle_bridge_message(&req, config_path);
        if writeln!(stdout, "{}", bridge_esc(&reply)).is_err() || stdout.flush().is_err() {
            break;
        }
    }
}

fn bridge_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn bridge_unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn resolve_config_path() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        let lower = exe.to_string_lossy().to_ascii_lowercase();
        if lower.contains("\\program files\\") || lower.contains("\\program files (x86)\\") {
            if let Ok(appdata) = env::var("APPDATA") {
                let dir = PathBuf::from(appdata).join("azpinyin");
                let _ = std::fs::create_dir_all(&dir);
                return dir.join("config.toml");
            }
        }
        #[cfg(target_os = "macos")]
        {
            let s = exe.to_string_lossy();
            if !s.contains("/target/debug/") && !s.contains("/target/release/") {
                if let Ok(home) = env::var("HOME") {
                    let dir = PathBuf::from(home)
                        .join("Library")
                        .join("Application Support")
                        .join("azpinyin");
                    let _ = std::fs::create_dir_all(&dir);
                    return dir.join("config.toml");
                }
            }
        }
    }
    let rel = PathBuf::from("data/config.toml");
    if rel.exists() {
        return rel;
    }
    if let Ok(exe) = env::current_exe() {
        let mut dir = exe.parent();
        let mut fallback_dir_match: Option<PathBuf> = None;
        for _ in 0..4 {
            let Some(d) = dir else {
                break;
            };
            let cand = d.join("data/config.toml");
            if cand.exists() {
                return cand;
            }
            if fallback_dir_match.is_none() && cand.parent().is_some_and(|p| p.exists()) {
                fallback_dir_match = Some(cand);
            }
            dir = d.parent();
        }
        if let Some(cand) = fallback_dir_match {
            return cand;
        }
    }
    rel
}

/// Pure, zero-port message dispatcher shared by WebView2 (`postMessage`) and unit tests.
pub fn handle_bridge_message(msg: &str, config_path: &Path) -> String {
    let user_dict_path = config_path
        .parent()
        .map(|p| p.join("user_dict.tsv"))
        .unwrap_or_else(|| PathBuf::from("data/user_dict.tsv"));

    if msg == "LOAD" {
        let cfg = AppConfig::load_or_default(config_path);
        return format!("CONFIG:{}", config_to_json(&cfg));
    }
    if msg == "RESET" {
        let cfg = AppConfig::default();
        let _ = cfg.save(config_path);
        let notified = send_ipc_request(&DaemonRequest::ReloadConfig).is_some();
        return format!("RESET:{}:{}", if notified { 1 } else { 0 }, config_to_json(&cfg));
    }
    if msg == "CLEAR_HISTORY" {
        let _ = std::fs::remove_file(&user_dict_path);
        let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
        return "INFO:已清除全部自学习词库与输入历史记录".to_string();
    }
    if msg == "LIST_USER_DICT" {
        let ud = if user_dict_path.exists() {
            UserDict::load_tsv(&user_dict_path).unwrap_or_default()
        } else {
            UserDict::new()
        };
        return format!("USERDICT:{}", user_dict_to_json(&ud));
    }
    if let Some(payload) = msg.strip_prefix("DEL_LEARNED:") {
        if let Some((py, text)) = payload.split_once('\t') {
            let mut ud = if user_dict_path.exists() {
                UserDict::load_tsv(&user_dict_path).unwrap_or_default()
            } else {
                UserDict::new()
            };
            ud.remove_learned_only(py, text);
            let _ = ud.save_tsv(&user_dict_path);
            let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
            return format!("USERDICT:{}", user_dict_to_json(&ud));
        }
    }
    if let Some(payload) = msg.strip_prefix("RESTORE_DELETED:") {
        if let Some((py, text)) = payload.split_once('\t') {
            let mut ud = if user_dict_path.exists() {
                UserDict::load_tsv(&user_dict_path).unwrap_or_default()
            } else {
                UserDict::new()
            };
            ud.restore_deleted(py, text);
            let _ = ud.save_tsv(&user_dict_path);
            let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
            return format!("USERDICT:{}", user_dict_to_json(&ud));
        }
    }
    if msg == "EXPORT_USER_DICT" {
        let export_path = config_path
            .parent()
            .map(|p| p.join("user_dict_export.tsv"))
            .unwrap_or_else(|| PathBuf::from("data/user_dict_export.tsv"));
        if user_dict_path.exists() {
            match std::fs::copy(&user_dict_path, &export_path) {
                Ok(_) => return format!("INFO:已导出自学习词汇到 {}", export_path.display()),
                Err(e) => return format!("ERROR:导出失败: {e}"),
            }
        } else {
            return "INFO:当前尚无自学习词汇记录".to_string();
        }
    }
    if let Some(import_body) = msg.strip_prefix("IMPORT_USER_DICT:") {
        if let Some(parent) = user_dict_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&user_dict_path, import_body) {
            Ok(()) => {
                let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                return "INFO:已导入自学习词汇并同步到后台引擎".to_string();
            }
            Err(e) => return format!("ERROR:导入失败: {e}"),
        }
    }
    if let Some(toml_body) = msg.strip_prefix("SAVE:") {
        let parsed = AppConfig::from_toml(toml_body);
        return match parsed.save(config_path) {
            Ok(()) => {
                let notified = send_ipc_request(&DaemonRequest::ReloadConfig).is_some();
                format!("SAVED:{}:{}", if notified { 1 } else { 0 }, config_to_json(&parsed))
            }
            Err(e) => format!("ERROR:{e}"),
        };
    }
    "ERROR:unknown command".to_string()
}

fn user_dict_to_json(ud: &UserDict) -> String {
    let learned: Vec<String> = ud
        .list_entries()
        .into_iter()
        .take(300)
        .map(|e| {
            format!(
                r#"{{"text":"{}","pinyin":"{}","count":{}}}"#,
                json_esc(&e.text),
                json_esc(&e.pinyin),
                e.count
            )
        })
        .collect();
    let deleted: Vec<String> = ud
        .list_deleted()
        .into_iter()
        .take(300)
        .map(|(py, text)| {
            format!(
                r#"{{"text":"{}","pinyin":"{}"}}"#,
                json_esc(&text),
                json_esc(&py)
            )
        })
        .collect();
    format!(
        r#"{{"learned":[{}],"deleted":[{}]}}"#,
        learned.join(","),
        deleted.join(",")
    )
}

pub fn config_to_json(cfg: &AppConfig) -> String {
    let scope = match cfg.state_scope {
        StateScope::PerWindow => "per_window",
        StateScope::PerApp => "per_app",
        StateScope::Global => "global",
    };
    let lang = match cfg.default_language {
        LanguageMode::Chinese => "chinese",
        LanguageMode::English => "english",
    };
    let punct = match cfg.default_punctuation {
        PunctuationMode::English => "english",
        PunctuationMode::Chinese => "chinese",
    };

    let app_rules: Vec<String> = cfg
        .app_rules
        .iter()
        .map(|(k, v)| format!("\"{}\":\"{}\"", json_esc(k), json_esc(v)))
        .collect();
    let custom_phrases: Vec<String> = cfg
        .custom_phrases
        .iter()
        .map(|(k, v)| format!("\"{}\":\"{}\"", json_esc(k), json_esc(v)))
        .collect();
    let snippets: Vec<String> = cfg
        .vmode_snippets
        .iter()
        .map(|(k, v)| format!("\"{}\":\"{}\"", json_esc(k), json_esc(v)))
        .collect();
    let presets: Vec<String> = Theme::all_presets()
        .iter()
        .map(|t| {
            format!(
                "{{\"id\":\"{}\",\"name\":\"{}\",\"bg\":\"{}\",\"border\":\"{}\",\"text\":\"{}\",\"preedit\":\"{}\",\"comment\":\"{}\",\"highlight_bg\":\"{}\",\"highlight_text\":\"{}\",\"badge_bg\":\"{}\",\"badge_text\":\"{}\"}}",
                json_esc(&t.id),
                json_esc(&t.name),
                t.background.to_hex(),
                t.border.to_hex(),
                t.text.to_hex(),
                t.preedit_text.to_hex(),
                t.comment_text.to_hex(),
                t.highlight_bg.to_hex(),
                t.highlight_text.to_hex(),
                t.badge_bg.to_hex(),
                t.badge_text.to_hex()
            )
        })
        .collect();

    format!(
        concat!(
            "{{",
            "\"state_scope\":\"{}\",",
            "\"default_language\":\"{}\",",
            "\"default_punctuation\":\"{}\",",
            "\"page_size\":{},",
            "\"enable_jianpin\":{},",
            "\"enable_mixed_english\":{},",
            "\"enable_auto_correct\":{},",
            "\"auto_space_cn_en\":{},",
            "\"enable_dynamic_rank\":{},",
            "\"enable_self_learning\":{},",
            "\"enable_vmode\":{},",
            "\"fuzzy\":{{",
            "\"z_zh\":{},\"c_ch\":{},\"s_sh\":{},\"l_n\":{},\"f_h\":{},\"r_l\":{},",
            "\"an_ang\":{},\"en_eng\":{},\"in_ing\":{},\"ian_iang\":{},\"uan_uang\":{}",
            "}},",
            "\"keymap\":{{",
            "\"toggle_punctuation\":\"{}\",",
            "\"toggle_lang_ctrl_space\":{},",
            "\"toggle_lang_shift\":{},",
            "\"toggle_lang_ctrl\":{},",
            "\"toggle_fullwidth_shift_space\":{},",
            "\"page_comma_period\":{},",
            "\"page_minus_equal\":{},",
            "\"page_brackets\":{},",
            "\"word_to_char_mode\":\"{}\",",
            "\"delete_candidate\":\"{}\"",
            "}},",
            "\"theme\":{{",
            "\"preset\":\"{}\",",
            "\"layout\":\"{}\",",
            "\"font_family\":\"{}\",",
            "\"font_size\":{:.1},",
            "\"corner_radius\":{:.1},",
            "\"custom_background\":\"{}\",",
            "\"custom_highlight_bg\":\"{}\",",
            "\"custom_text\":\"{}\"",
            "}},",
            "\"app_rules\":{{{}}},",
            "\"custom_phrases\":{{{}}},",
            "\"vmode_snippets\":{{{}}},",
            "\"presets\":[{}]",
            "}}"
        ),
        scope,
        lang,
        punct,
        cfg.page_size,
        cfg.enable_jianpin,
        cfg.enable_mixed_english,
        cfg.enable_auto_correct,
        cfg.auto_space_cn_en,
        cfg.enable_dynamic_rank,
        cfg.enable_self_learning,
        cfg.enable_vmode,
        cfg.fuzzy.z_zh,
        cfg.fuzzy.c_ch,
        cfg.fuzzy.s_sh,
        cfg.fuzzy.l_n,
        cfg.fuzzy.f_h,
        cfg.fuzzy.r_l,
        cfg.fuzzy.an_ang,
        cfg.fuzzy.en_eng,
        cfg.fuzzy.in_ing,
        cfg.fuzzy.ian_iang,
        cfg.fuzzy.uan_uang,
        json_esc(&cfg.key_toggle_punctuation),
        cfg.toggle_lang_ctrl_space,
        cfg.toggle_lang_shift,
        cfg.toggle_lang_ctrl,
        cfg.toggle_fullwidth_shift_space,
        cfg.page_comma_period,
        cfg.page_minus_equal,
        cfg.page_brackets,
        json_esc(&cfg.word_to_char_mode),
        json_esc(&cfg.key_delete_candidate),
        json_esc(&cfg.theme_preset),
        cfg.layout.as_str(),
        json_esc(&cfg.font_family),
        cfg.font_size,
        cfg.corner_radius,
        json_esc(cfg.custom_background.as_deref().unwrap_or("")),
        json_esc(cfg.custom_highlight_bg.as_deref().unwrap_or("")),
        json_esc(cfg.custom_text.as_deref().unwrap_or("")),
        app_rules.join(","),
        custom_phrases.join(","),
        snippets.join(","),
        presets.join(","),
    )
}

fn json_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(windows)]
mod win_webview2 {
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::rc::Rc;

    use webview2_com::Microsoft::Web::WebView2::Win32::{
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
        ICoreWebView2Environment, ICoreWebView2WebMessageReceivedEventArgs,
    };
    use webview2_com::{
        take_pwstr, CreateCoreWebView2ControllerCompletedHandler,
        CreateCoreWebView2EnvironmentCompletedHandler, WebMessageReceivedEventHandler,
    };
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW,
        GetWindowLongPtrW, LoadCursorW, PostQuitMessage, RegisterClassExW, SetWindowLongPtrW,
        SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
        GWLP_USERDATA, IDC_ARROW, MSG, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW, WM_DESTROY, WM_SIZE,
        WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
    };

    use super::{handle_bridge_message, INDEX_HTML};

    const CLASS_NAME: PCWSTR = w!("AzPinyinWebView2Settings");

    struct HostState {
        controller: Option<ICoreWebView2Controller>,
    }

    pub fn run_webview2_settings(config_path: PathBuf) -> windows_core::Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let style = WS_OVERLAPPEDWINDOW;
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                CLASS_NAME,
                w!("azpinyin 设置中心"),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                980,
                680,
                None,
                None,
                Some(hinst),
                None,
            )?
        };

        // Enable Windows 11 dark titlebar to match Fluent dark UI seamlessly
        unsafe {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const _ as *const std::ffi::c_void,
                std::mem::size_of_val(&dark) as u32,
            );
        }

        // DPI-accurate outer window sizing (980x680 DIPs)
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: (980 * dpi as i32) / 96,
            bottom: (680 * dpi as i32) / 96,
        };
        unsafe {
            let _ = AdjustWindowRectExForDpi(&mut rc, style, false, Default::default(), dpi);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOMOVE | SWP_NOZORDER,
            );
        }

        let host_state = Rc::new(RefCell::new(HostState { controller: None }));
        let raw_ptr = Rc::into_raw(Rc::clone(&host_state));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_ptr as isize);
            let _ = ShowWindow(hwnd, SW_SHOW);
        }

        // Keep WebView2 user-data cache inside %TEMP% so the workspace never gets polluted
        let user_data_dir = std::env::temp_dir().join("azpinyin-webview2-profile");
        let user_data_w = to_wide(&user_data_dir.to_string_lossy());
        let state_for_env = Rc::clone(&host_state);
        let cfg_for_env = config_path;

        let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |res, env: Option<ICoreWebView2Environment>| {
                res?;
                let Some(env) = env else {
                    return Ok(());
                };
                let state_for_ctrl = Rc::clone(&state_for_env);
                let cfg_for_ctrl = cfg_for_env.clone();
                let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                    move |res, controller: Option<ICoreWebView2Controller>| {
                        res?;
                        let Some(controller) = controller else {
                            return Ok(());
                        };

                        let mut bounds = RECT::default();
                        unsafe {
                            let _ = GetClientRect(hwnd, &mut bounds);
                            let _ = controller.SetBounds(bounds);
                            let _ = controller.SetIsVisible(true);
                        }

                        if let Ok(webview) = unsafe { controller.CoreWebView2() } {
                            configure_webview(&webview, cfg_for_ctrl.clone());
                        }
                        state_for_ctrl.borrow_mut().controller = Some(controller);
                        Ok(())
                    },
                ));
                unsafe { env.CreateCoreWebView2Controller(hwnd, &ctrl_handler) }
            },
        ));

        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(user_data_w.as_ptr()),
                None,
                &env_handler,
            )?;
        }

        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<HostState>;
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Rc::from_raw(ptr));
            }
            CoUninitialize();
        }
        Ok(())
    }

    fn configure_webview(webview: &ICoreWebView2, config_path: PathBuf) {
        if let Ok(settings) = unsafe { webview.Settings() } {
            unsafe {
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
                let _ = settings.SetIsWebMessageEnabled(true);
            }
        }

        let mut token = 0i64;
        let msg_handler = WebMessageReceivedEventHandler::create(Box::new(
            move |wv: Option<ICoreWebView2>,
                  args: Option<ICoreWebView2WebMessageReceivedEventArgs>| {
                let (Some(wv), Some(args)) = (wv, args) else {
                    return Ok(());
                };
                let mut raw = PWSTR::null();
                if unsafe { args.TryGetWebMessageAsString(&mut raw) }.is_ok() {
                    let text = take_pwstr(raw);
                    let reply = handle_bridge_message(&text, &config_path);
                    let reply_w = to_wide(&reply);
                    let _ = unsafe { wv.PostWebMessageAsString(PCWSTR(reply_w.as_ptr())) };
                }
                Ok(())
            },
        ));
        unsafe {
            let _ = webview.add_WebMessageReceived(&msg_handler, &mut token);
        }

        let html_w = to_wide(INDEX_HTML);
        unsafe {
            let _ = webview.NavigateToString(PCWSTR(html_w.as_ptr()));
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SIZE => {
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<HostState> };
                if !ptr.is_null() {
                    let state = unsafe { &*ptr };
                    if let Some(ctrl) = state.borrow().controller.as_ref() {
                        let mut bounds = RECT::default();
                        unsafe {
                            let _ = GetClientRect(hwnd, &mut bounds);
                            let _ = ctrl.SetBounds(bounds);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_load_save_reset_roundtrip() {
        let tmp_cfg = std::env::temp_dir().join("azpinyin_wv2_bridge_test.toml");
        let _ = std::fs::remove_file(&tmp_cfg);

        let load_res = handle_bridge_message("LOAD", &tmp_cfg);
        assert!(load_res.starts_with("CONFIG:"));
        assert!(load_res.contains("\"state_scope\":\"per_window\""));

        let save_cmd = "SAVE:[general]\nstate_scope = \"per_app\"\npage_size = 7\n[fuzzy]\nz_zh = true\n[theme]\npreset = \"tokyo_night\"\nlayout = \"vertical\"\n";
        let save_res = handle_bridge_message(save_cmd, &tmp_cfg);
        assert!(save_res.starts_with("SAVED:"));
        assert!(save_res.contains("\"preset\":\"tokyo_night\""));
        assert!(save_res.contains("\"z_zh\":true"));

        let load2 = handle_bridge_message("LOAD", &tmp_cfg);
        assert!(load2.contains("\"layout\":\"vertical\""));
        assert!(load2.contains("\"page_size\":7"));

        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[test]
    fn bridge_escape_roundtrip_preserves_multiline_toml() {
        let sample = "SAVE:[general]\nstate_scope = \"per_window\"\r\npath = \"C:\\\\a\\\\b\"\n";
        let wire = bridge_esc(sample);
        assert!(!wire.contains('\n') && !wire.contains('\r'));
        assert_eq!(bridge_unesc(&wire), sample);
    }
}
