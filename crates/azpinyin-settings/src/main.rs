#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod setup_sign;

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use azpinyin_config::{AppConfig, Theme};
use azpinyin_core::{LanguageMode, PunctuationMode, StateScope};
use azpinyin_lm::{GramModel, UserDict};
use azpinyin_proto::{send_ipc_request, DaemonRequest};

#[cfg(windows)]
const INDEX_HTML: &str = include_str!("ui.html");

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    #[cfg(windows)]
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "--setup-stop" => {
                setup_sign::graceful_stop_daemon();
                return;
            }
            "--setup-sign" => {
                if let Err(e) = setup_sign::setup_sign_files(&args[1..]) {
                    eprintln!("setup-sign error: {e}");
                    std::process::exit(1);
                }
                return;
            }
            "--setup-cleanup-certs" => {
                setup_sign::cleanup_local_certs();
                return;
            }
            _ => {}
        }
    }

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
        cancel_active_gram_download();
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
    cancel_active_gram_download();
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
    if msg == "GET_ABOUT" {
        return format!("ABOUT:{}", about_to_json(config_path, &user_dict_path));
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
    if msg == "LIST_GRAMS" {
        return format!("GRAMS:{}", grams_to_json(config_path));
    }
    if msg == "GRAM_STATUS" {
        return format!("GRAMSTATUS:{}", gram_download_status_json());
    }
    if msg == "CANCEL_GRAM_DOWNLOAD" {
        cancel_active_gram_download();
        return format!("GRAMS:{}", grams_to_json(config_path));
    }
    if let Some(selected) = msg.strip_prefix("SELECT_GRAM:") {
        let sel = selected.trim();
        let mut cfg = AppConfig::load_or_default(config_path);
        cfg.gram_model = if sel.is_empty() {
            "auto".to_string()
        } else {
            sel.to_string()
        };
        return match cfg.save(config_path) {
            Ok(()) => {
                let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
                format!("GRAMS:{}", grams_to_json(config_path))
            }
            Err(e) => format!("ERROR:切换语言模型失败: {e}"),
        };
    }
    if let Some(payload) = msg.strip_prefix("DOWNLOAD_GRAM:") {
        let mut parts = payload.splitn(3, '\t');
        let filename = parts.next().unwrap_or("").trim();
        let url = parts.next().unwrap_or("").trim();
        let approx_bytes: u64 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        if let Err(e) = start_gram_download(config_path, filename, url, approx_bytes) {
            return format!("ERROR:{e}");
        }
        return format!("GRAMS:{}", grams_to_json(config_path));
    }
    if let Some(filename) = msg.strip_prefix("DELETE_GRAM:") {
        if let Err(e) = delete_local_gram(config_path, filename.trim()) {
            return format!("ERROR:{e}");
        }
        return format!("GRAMS:{}", grams_to_json(config_path));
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

fn app_version() -> String {
    if let Ok(v) = std::env::var("AZPINYIN_BUNDLE_VERSION") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    env!("AZPINYIN_APP_VERSION").to_string()
}

fn platform_label() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os} ({arch})")
}

fn about_to_json(config_path: &Path, user_dict_path: &Path) -> String {
    let version = app_version();
    let git_commit = env!("AZPINYIN_GIT_COMMIT");
    let platform = platform_label();
    let daemon_online = send_ipc_request(&DaemonRequest::Ping).is_some();
    format!(
        "{{\"version\":\"{}\",\"git_commit\":\"{}\",\"platform\":\"{}\",\"daemon_online\":{},\"config_path\":\"{}\",\"user_dict_path\":\"{}\",\"license\":\"MIT\",\"repo_url\":\"https://github.com/azraelrabbit/azpinyin\"}}",
        json_esc(&version),
        json_esc(git_commit),
        json_esc(&platform),
        daemon_online,
        json_esc(&config_path.display().to_string()),
        json_esc(&user_dict_path.display().to_string()),
    )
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
            "\"default_traditional\":{},",
            "\"traditional_style\":\"{}\",",
            "\"page_size\":{},",
            "\"enable_jianpin\":{},",
            "\"enable_mixed_english\":{},",
            "\"enable_auto_correct\":{},",
            "\"auto_space_cn_en\":{},",
            "\"enable_emoji_suggestions\":{},",
            "\"auto_halfwidth_punct_after_digit\":{},",
            "\"enable_dynamic_rank\":{},",
            "\"enable_self_learning\":{},",
            "\"enable_vmode\":{},",
            "\"gram_model\":\"{}\",",
            "\"fuzzy\":{{",
            "\"z_zh\":{},\"c_ch\":{},\"s_sh\":{},\"l_n\":{},\"f_h\":{},\"r_l\":{},",
            "\"an_ang\":{},\"en_eng\":{},\"in_ing\":{},\"ian_iang\":{},\"uan_uang\":{}",
            "}},",
            "\"keymap\":{{",
            "\"toggle_punctuation\":\"{}\",",
            "\"toggle_traditional\":\"{}\",",
            "\"toggle_lang_ctrl_space\":{},",
            "\"toggle_lang_ctrl_shift\":{},",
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
            "\"show_preedit_in_popup\":{},",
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
        cfg.default_traditional,
        cfg.traditional_style.as_str(),
        cfg.page_size,
        cfg.enable_jianpin,
        cfg.enable_mixed_english,
        cfg.enable_auto_correct,
        cfg.auto_space_cn_en,
        cfg.enable_emoji_suggestions,
        cfg.auto_halfwidth_punct_after_digit,
        cfg.enable_dynamic_rank,
        cfg.enable_self_learning,
        cfg.enable_vmode,
        json_esc(&cfg.gram_model),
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
        json_esc(&cfg.key_toggle_traditional),
        cfg.toggle_lang_ctrl_space,
        cfg.toggle_lang_ctrl_shift,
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
        cfg.show_preedit_in_popup,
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

struct GramCatalogEntry {
    id: &'static str,
    name: &'static str,
    filename: &'static str,
    approx_bytes: u64,
    desc: &'static str,
    url: &'static str,
}

const GRAM_CATALOG: &[GramCatalogEntry] = &[
    GramCatalogEntry {
        id: "wanxiang-lts-zh-hans",
        name: "万象 LTS 简体增强模型（推荐 · CC BY 4.0）",
        filename: "wanxiang-lts-zh-hans.gram",
        approx_bytes: 384_000_000,
        desc: "大规模现代中文语料训练（amzxyz/RIME-LMDG，CC BY 4.0），整句与现代口语极佳；零拷贝 mmap 仅占 ~1-2 MB 私有内存",
        url: "https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hans.gram",
    },
    GramCatalogEntry {
        id: "wanxiang-lts-zh-hant",
        name: "万象 LTS 繁体增强模型（CC BY 4.0）",
        filename: "wanxiang-lts-zh-hant.gram",
        approx_bytes: 185_000_000,
        desc: "面向繁体中文语境的万象 LTS 语法模型（amzxyz/RIME-LMDG，CC BY 4.0，按需下载）",
        url: "https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hant.gram",
    },
    GramCatalogEntry {
        id: "rime-essay-zh-hans",
        name: "Rime 官方轻量模型（LGPL-3.0）",
        filename: "zh-hans-t-essay-bgw.gram",
        approx_bytes: 40_925_228,
        desc: "经典轻量八股文语法模型（lotem/rime-octagram-data，LGPL-3.0），体积仅约 39 MB，下载最快",
        url: "https://github.com/lotem/rime-octagram-data/releases/latest/download/zh-hans-t-essay-bgw.gram",
    },
];

#[derive(Default)]
struct GramDownloadState {
    active: bool,
    filename: String,
    downloaded_bytes: u64,
    approx_bytes: u64,
    finished: bool,
    message: String,
    error: String,
    cancel: Option<Arc<AtomicBool>>,
}

static GRAM_DL_STATE: OnceLock<Mutex<GramDownloadState>> = OnceLock::new();

fn gram_dl_state() -> &'static Mutex<GramDownloadState> {
    GRAM_DL_STATE.get_or_init(|| Mutex::new(GramDownloadState::default()))
}

fn is_safe_gram_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.ends_with(".gram")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn user_models_dir(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("models"))
        .unwrap_or_else(|| PathBuf::from("data/models"))
}

fn candidate_gram_dirs(config_path: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let models = user_models_dir(config_path);
    dirs.push(models);
    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            let raw = parent.join("raw");
            if !dirs.contains(&raw) {
                dirs.push(raw);
            }
        }
    }
    if let Ok(exe) = env::current_exe() {
        let mut dir = exe.parent();
        for _ in 0..4 {
            let Some(d) = dir else {
                break;
            };
            let cand = d.join("data").join("raw");
            if cand.is_dir() && !dirs.contains(&cand) {
                dirs.push(cand);
            }
            dir = d.parent();
        }
    }
    let rel_raw = PathBuf::from("data/raw");
    if rel_raw.is_dir() && !dirs.contains(&rel_raw) {
        dirs.push(rel_raw);
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = env::var("HOME") {
        let sup = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("azpinyin")
            .join("data")
            .join("raw");
        if sup.is_dir() && !dirs.contains(&sup) {
            dirs.push(sup);
        }
    }
    dirs
}

struct DiscoveredGram {
    filename: String,
    size_bytes: u64,
    path: PathBuf,
    removable: bool,
}

fn scan_installed_grams(config_path: &Path) -> BTreeMap<String, DiscoveredGram> {
    let writable_dir = user_models_dir(config_path);
    let mut found: BTreeMap<String, DiscoveredGram> = BTreeMap::new();
    for dir in candidate_gram_dirs(config_path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let is_writable = dir == writable_dir;
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("gram") {
                continue;
            }
            let Some(fname) = p.file_name().and_then(|s| s.to_str()).map(str::to_string) else {
                continue;
            };
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if size_bytes == 0 {
                continue;
            }
            found.entry(fname.clone()).or_insert(DiscoveredGram {
                filename: fname,
                size_bytes,
                path: p,
                removable: is_writable,
            });
        }
    }
    found
}

fn resolve_active_gram_name(selected: &str, found: &BTreeMap<String, DiscoveredGram>) -> String {
    let trimmed = selected.trim();
    if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("off") {
        return String::new();
    }
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        for pref in ["wanxiang-lts-zh-hans.gram", "zh-hans-t-essay-bgw.gram"] {
            if found.contains_key(pref) {
                return pref.to_string();
            }
        }
        return found.keys().next().cloned().unwrap_or_default();
    }
    if found.contains_key(trimmed) {
        return trimmed.to_string();
    }
    let p = Path::new(trimmed);
    if p.is_absolute() && p.is_file() {
        return p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(trimmed)
            .to_string();
    }
    String::new()
}

fn gram_download_status_json() -> String {
    let st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
    format!(
        r#"{{"active":{},"filename":"{}","downloaded_bytes":{},"approx_bytes":{},"finished":{},"message":"{}","error":"{}"}}"#,
        st.active,
        json_esc(&st.filename),
        st.downloaded_bytes,
        st.approx_bytes,
        st.finished,
        json_esc(&st.message),
        json_esc(&st.error),
    )
}

fn grams_to_json(config_path: &Path) -> String {
    let cfg = AppConfig::load_or_default(config_path);
    let models_dir = user_models_dir(config_path);
    let found = scan_installed_grams(config_path);
    let active_resolved = resolve_active_gram_name(&cfg.gram_model, &found);

    let catalog: Vec<String> = GRAM_CATALOG
        .iter()
        .map(|item| {
            let inst = found.get(item.filename);
            format!(
                r#"{{"id":"{}","name":"{}","filename":"{}","approx_bytes":{},"desc":"{}","url":"{}","installed":{},"size_bytes":{},"path":"{}","removable":{}}}"#,
                json_esc(item.id),
                json_esc(item.name),
                json_esc(item.filename),
                item.approx_bytes,
                json_esc(item.desc),
                json_esc(item.url),
                inst.is_some(),
                inst.map(|d| d.size_bytes).unwrap_or(0),
                json_esc(&inst.map(|d| d.path.to_string_lossy().into_owned()).unwrap_or_default()),
                inst.map(|d| d.removable).unwrap_or(false),
            )
        })
        .collect();

    let local_files: Vec<String> = found
        .values()
        .map(|d| {
            format!(
                r#"{{"filename":"{}","size_bytes":{},"path":"{}","removable":{}}}"#,
                json_esc(&d.filename),
                d.size_bytes,
                json_esc(&d.path.to_string_lossy()),
                d.removable
            )
        })
        .collect();

    format!(
        r#"{{"selected":"{}","active_resolved":"{}","models_dir":"{}","catalog":[{}],"local_files":[{}],"download":{}}}"#,
        json_esc(&cfg.gram_model),
        json_esc(&active_resolved),
        json_esc(&models_dir.to_string_lossy()),
        catalog.join(","),
        local_files.join(","),
        gram_download_status_json(),
    )
}

fn cancel_active_gram_download() {
    let mut st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(flag) = st.cancel.as_ref() {
        flag.store(true, Ordering::SeqCst);
    }
    if st.active {
        st.message = "正在取消下载…".to_string();
    }
}

fn replace_file_with_daemon_unmap(
    part_path: &Path,
    target_path: &Path,
    config_path: &Path,
) -> Result<(), String> {
    if target_path.exists() && std::fs::remove_file(target_path).is_err() {
        // On Windows, `azpinyin-daemon` may hold an active read-only mmap on `target_path`.
        // Temporarily unload `.gram` in daemon, swap the file atomically, then let caller select & reload it.
        let mut tmp_cfg = AppConfig::load_or_default(config_path);
        let prev = tmp_cfg.gram_model.clone();
        tmp_cfg.gram_model = "none".to_string();
        let _ = tmp_cfg.save(config_path);
        let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
        thread::sleep(Duration::from_millis(120));
        if let Err(e) = std::fs::remove_file(target_path) {
            tmp_cfg.gram_model = prev;
            let _ = tmp_cfg.save(config_path);
            let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
            return Err(format!("无法覆盖正在使用的旧模型文件: {e}"));
        }
    }
    std::fs::rename(part_path, target_path).map_err(|e| format!("保存模型文件失败: {e}"))
}

fn delete_local_gram(config_path: &Path, filename: &str) -> Result<(), String> {
    if !is_safe_gram_filename(filename) {
        return Err("非法模型文件名".to_string());
    }
    let target = user_models_dir(config_path).join(filename);
    if !target.is_file() {
        return Err("仅支持删除通过设置中心下载到用户目录的 .gram 文件".to_string());
    }

    // If this model may be currently active, unload first so Windows releases mmap handle cleanly
    let mut cfg = AppConfig::load_or_default(config_path);
    let was_selected = cfg.gram_model == filename || cfg.gram_model.eq_ignore_ascii_case("auto");
    if was_selected {
        cfg.gram_model = "none".to_string();
        let _ = cfg.save(config_path);
        let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
        thread::sleep(Duration::from_millis(120));
    }

    let res = std::fs::remove_file(&target).map_err(|e| format!("删除失败: {e}"));
    if was_selected {
        cfg.gram_model = "auto".to_string();
        let _ = cfg.save(config_path);
        let _ = send_ipc_request(&DaemonRequest::ReloadConfig);
    }
    res
}

fn start_gram_download(
    config_path: &Path,
    filename: &str,
    url: &str,
    approx_bytes: u64,
) -> Result<(), String> {
    if !is_safe_gram_filename(filename) {
        return Err("模型文件名必须以 .gram 结尾且仅包含字母、数字、点、横杠或下划线".to_string());
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("下载地址必须以 https:// 或 http:// 开头".to_string());
    }

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
        if st.active {
            return Err(format!("正在下载 {}，请等待完成或先取消", st.filename));
        }
        st.active = true;
        st.filename = filename.to_string();
        st.downloaded_bytes = 0;
        st.approx_bytes = approx_bytes;
        st.finished = false;
        st.message = format!("正在连接并下载 {filename}…");
        st.error.clear();
        st.cancel = Some(Arc::clone(&cancel));
    }

    let models_dir = user_models_dir(config_path);
    let cfg_path = config_path.to_path_buf();
    let fname = filename.to_string();
    let url_owned = url.to_string();

    thread::spawn(move || {
        let result: Result<String, String> = (|| {
            std::fs::create_dir_all(&models_dir)
                .map_err(|e| format!("创建模型目录失败: {e}"))?;
            let part_path = models_dir.join(format!("{fname}.part"));
            let target_path = models_dir.join(&fname);
            let _ = std::fs::remove_file(&part_path);

            let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
            let mut cmd = Command::new(curl_bin);
            cmd.args([
                "-fL",
                "--connect-timeout",
                "15",
                "--retry",
                "2",
                "--silent",
                "--show-error",
            ]);
            if let Some(proxy) = detect_system_http_proxy() {
                cmd.arg("--proxy").arg(proxy);
            }
            cmd.arg("--output")
                .arg(&part_path)
                .arg(&url_owned)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());

            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }

            let mut child = cmd
                .spawn()
                .map_err(|e| format!("无法启动系统下载工具 {curl_bin}: {e}"))?;

            loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&part_path);
                    return Err("已取消下载".to_string());
                }

                if let Ok(meta) = std::fs::metadata(&part_path) {
                    let mut st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
                    st.downloaded_bytes = meta.len();
                    let mb = meta.len() as f64 / (1024.0 * 1024.0);
                    if st.approx_bytes > 0 {
                        let pct = ((meta.len() as f64 / st.approx_bytes as f64) * 100.0).min(99.0);
                        st.message = format!("正在下载 {fname}：{mb:.1} MB ({pct:.0}%)");
                    } else {
                        st.message = format!("正在下载 {fname}：{mb:.1} MB");
                    }
                }

                match child.try_wait() {
                    Ok(Some(status)) => {
                        if !status.success() {
                            let mut err_txt = String::new();
                            if let Some(mut se) = child.stderr.take() {
                                use std::io::Read;
                                let _ = se.read_to_string(&mut err_txt);
                            }
                            let _ = std::fs::remove_file(&part_path);
                            let detail = err_txt.trim();
                            return Err(if detail.is_empty() {
                                format!("下载失败（curl 退出码 {:?}），建议切换镜像源重试", status.code())
                            } else {
                                format!("下载失败：{detail}")
                            });
                        }
                        break;
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(250)),
                    Err(e) => {
                        let _ = child.kill();
                        let _ = std::fs::remove_file(&part_path);
                        return Err(format!("等待下载进程失败: {e}"));
                    }
                }
            }

            {
                let mut st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
                st.message = format!("正在校验 {fname} 二进制格式…");
            }
            // Validate downloaded file is a real Rime::Grammar/1.0 binary before replacing
            {
                let parsed = GramModel::load(&part_path)
                    .map_err(|e| format!("模型校验失败（下载文件可能损坏或被代理页拦截）: {e}"))?;
                if parsed.unit_count() == 0 {
                    return Err("模型校验失败：Double-Array 节点为空".to_string());
                }
            }

            replace_file_with_daemon_unmap(&part_path, &target_path, &cfg_path)?;

            // Auto-select downloaded model and hot-reload daemon immediately
            let mut cfg = AppConfig::load_or_default(&cfg_path);
            cfg.gram_model = fname.clone();
            let _ = cfg.save(&cfg_path);
            let notified = send_ipc_request(&DaemonRequest::ReloadConfig).is_some();

            Ok(if notified {
                format!("已下载并热切换至 {fname}！")
            } else {
                format!("已下载并选中 {fname}（下次启动后台引擎自动生效）")
            })
        })();

        let mut st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
        st.active = false;
        st.finished = true;
        st.cancel = None;
        match result {
            Ok(msg) => {
                st.message = msg;
                st.error.clear();
            }
            Err(err) => {
                st.error = err;
                st.message.clear();
            }
        }
    });

    Ok(())
}

fn detect_system_http_proxy() -> Option<String> {
    for k in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        if let Ok(v) = env::var(k) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    #[cfg(windows)]
    {
        use windows::core::w;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            REG_VALUE_TYPE,
        };
        let mut hkey = HKEY::default();
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey) }.is_ok()
        {
            let mut enabled: u32 = 0;
            let mut en_len = std::mem::size_of::<u32>() as u32;
            let mut ty = REG_VALUE_TYPE::default();
            let is_enabled = unsafe {
                RegQueryValueExW(
                    hkey,
                    w!("ProxyEnable"),
                    None,
                    Some(&mut ty),
                    Some(&mut enabled as *mut u32 as *mut u8),
                    Some(&mut en_len),
                )
            }
            .is_ok()
                && enabled != 0;

            let mut proxy_out = None;
            if is_enabled {
                let mut buf = [0u16; 256];
                let mut byte_len = (buf.len() * 2) as u32;
                if unsafe {
                    RegQueryValueExW(
                        hkey,
                        w!("ProxyServer"),
                        None,
                        Some(&mut ty),
                        Some(buf.as_mut_ptr() as *mut u8),
                        Some(&mut byte_len),
                    )
                }
                .is_ok()
                    && byte_len >= 2
                {
                    let units = (byte_len as usize / 2).min(buf.len());
                    let s = String::from_utf16_lossy(&buf[..units])
                        .trim_end_matches('\0')
                        .trim()
                        .to_string();
                    if !s.is_empty() {
                        // ProxyServer may be `127.0.0.1:7890` or `http=127.0.0.1:7890;https=127.0.0.1:7890`
                        let picked = if s.contains('=') {
                            s.split(';')
                                .find_map(|seg| seg.strip_prefix("https="))
                                .or_else(|| s.split(';').find_map(|seg| seg.strip_prefix("http=")))
                                .unwrap_or(&s)
                                .to_string()
                        } else {
                            s
                        };
                        if !picked.is_empty() {
                            proxy_out = Some(if picked.contains("://") {
                                picked
                            } else {
                                format!("http://{picked}")
                            });
                        }
                    }
                }
            }
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return proxy_out;
        }
    }
    None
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
        GetWindowLongPtrW, LoadCursorW, LoadImageW, PostQuitMessage, RegisterClassExW,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
        CW_USEDEFAULT, GWLP_USERDATA, HICON, IDC_ARROW, IMAGE_ICON, LR_DEFAULTCOLOR, MSG,
        SWP_NOMOVE, SWP_NOZORDER, SW_SHOW, WM_DESTROY, WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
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
        let app_icon = unsafe {
            LoadImageW(
                Some(hinst),
                PCWSTR(101usize as *const u16),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTCOLOR,
            )
            .ok()
            .map(|h| HICON(h.0))
            .unwrap_or_default()
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hIcon: app_icon,
            hIconSm: app_icon,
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

    #[test]
    fn bridge_gram_list_select_and_filename_safety() {
        assert!(is_safe_gram_filename("wanxiang-lts-zh-hans.gram"));
        assert!(!is_safe_gram_filename("../evil.gram"));
        assert!(!is_safe_gram_filename("a/b.gram"));
        assert!(!is_safe_gram_filename("not_a_gram.txt"));

        let tmp_cfg = std::env::temp_dir().join("azpinyin_gram_bridge_test.toml");
        let _ = std::fs::remove_file(&tmp_cfg);

        let list = handle_bridge_message("LIST_GRAMS", &tmp_cfg);
        assert!(list.starts_with("GRAMS:"));
        assert!(list.contains("wanxiang-lts-zh-hans.gram"));
        assert!(list.contains("zh-hans-t-essay-bgw.gram"));

        let sel = handle_bridge_message("SELECT_GRAM:none", &tmp_cfg);
        assert!(sel.starts_with("GRAMS:"));
        assert!(sel.contains("\"selected\":\"none\""));

        let status = handle_bridge_message("GRAM_STATUS", &tmp_cfg);
        assert!(status.starts_with("GRAMSTATUS:"));

        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[test]
    fn bridge_about_returns_version_and_metadata() {
        let tmp_cfg = std::env::temp_dir().join("azpinyin_about_bridge_test.toml");
        let resp = handle_bridge_message("GET_ABOUT", &tmp_cfg);
        assert!(resp.starts_with("ABOUT:"));
        assert!(resp.contains("\"version\":\""));
        assert!(resp.contains("\"git_commit\":\""));
        assert!(resp.contains("\"platform\":\""));
        assert!(resp.contains("\"license\":\"MIT\""));
        assert!(resp.contains("azraelrabbit/azpinyin"));
    }
}
