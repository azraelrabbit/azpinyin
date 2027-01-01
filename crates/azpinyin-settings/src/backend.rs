use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use azpinyin_config::AppConfig;
#[cfg(target_os = "linux")]
use azpinyin_config::Theme;
use azpinyin_lm::{GramModel, UserDict};
use azpinyin_proto::{send_ipc_request, DaemonRequest};

pub struct GramCatalogEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub filename: &'static str,
    pub approx_bytes: u64,
    pub desc: &'static str,
    pub url: &'static str,
}

pub const GRAM_CATALOG: &[GramCatalogEntry] = &[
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

#[derive(Debug, Clone)]
pub struct DiscoveredGram {
    pub filename: String,
    pub size_bytes: u64,
    #[allow(dead_code)]
    pub path: PathBuf,
    pub removable: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GramDownloadSnapshot {
    pub active: bool,
    #[allow(dead_code)]
    pub filename: String,
    pub downloaded_bytes: u64,
    pub approx_bytes: u64,
    pub finished: bool,
    pub message: String,
    pub error: String,
}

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

pub fn gram_download_snapshot() -> GramDownloadSnapshot {
    let st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
    GramDownloadSnapshot {
        active: st.active,
        filename: st.filename.clone(),
        downloaded_bytes: st.downloaded_bytes,
        approx_bytes: st.approx_bytes,
        finished: st.finished,
        message: st.message.clone(),
        error: st.error.clone(),
    }
}

pub fn clear_finished_gram_status() {
    let mut st = gram_dl_state().lock().unwrap_or_else(|e| e.into_inner());
    if !st.active {
        st.finished = false;
        st.message.clear();
        st.error.clear();
    }
}

pub fn is_safe_gram_filename(name: &str) -> bool {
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

#[cfg(target_os = "linux")]
fn linux_config_dir() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Some(PathBuf::from(xdg).join("azpinyin"));
        }
    }
    env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".config").join("azpinyin"))
}

#[cfg(target_os = "linux")]
fn linux_data_dir() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return Some(PathBuf::from(xdg).join("azpinyin"));
        }
    }
    env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local").join("share").join("azpinyin"))
}

pub fn resolve_config_path() -> PathBuf {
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
        #[cfg(target_os = "linux")]
        {
            let s = exe.to_string_lossy();
            if !s.contains("/target/debug/") && !s.contains("/target/release/") {
                if let Some(dir) = linux_config_dir() {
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

/// Resolve the user's writable `user_dict.tsv` path consistently with `azpinyin-daemon`.
/// On Linux installed mode (XDG config dir), user data lives under `$XDG_DATA_HOME/azpinyin/`.
pub fn resolve_user_dict_path(config_path: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if let (Some(cfg_dir), Some(data_dir)) = (linux_config_dir(), linux_data_dir()) {
        if config_path.parent() == Some(cfg_dir.as_path()) {
            let _ = std::fs::create_dir_all(&data_dir);
            return data_dir.join("user_dict.tsv");
        }
    }
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("user_dict.tsv"))
        .unwrap_or_else(|| PathBuf::from("data/user_dict.tsv"))
}

pub fn user_models_dir(config_path: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if let (Some(cfg_dir), Some(data_dir)) = (linux_config_dir(), linux_data_dir()) {
        if config_path.parent() == Some(cfg_dir.as_path()) {
            return data_dir.join("models");
        }
    }
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("models"))
        .unwrap_or_else(|| PathBuf::from("data/models"))
}

pub fn candidate_gram_dirs(config_path: &Path) -> Vec<PathBuf> {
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
        for base in [
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("azpinyin"),
            PathBuf::from("/Library/Application Support/azpinyin"),
        ] {
            let sup = base.join("data").join("raw");
            if sup.is_dir() && !dirs.contains(&sup) {
                dirs.push(sup);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(data_dir) = linux_data_dir() {
            for cand in [data_dir.join("raw"), data_dir.join("data").join("raw")] {
                if cand.is_dir() && !dirs.contains(&cand) {
                    dirs.push(cand);
                }
            }
        }
        for sys_base in ["/usr/local/share/azpinyin", "/usr/share/azpinyin"] {
            let base = PathBuf::from(sys_base);
            for cand in [base.join("models"), base.join("raw"), base.join("data").join("raw")] {
                if cand.is_dir() && !dirs.contains(&cand) {
                    dirs.push(cand);
                }
            }
        }
    }
    dirs
}

pub fn scan_installed_grams(config_path: &Path) -> BTreeMap<String, DiscoveredGram> {
    let writable_dir = user_models_dir(config_path);
    let mut found: BTreeMap<String, DiscoveredGram> = BTreeMap::new();
    for dir in candidate_gram_dirs(config_path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension().is_none_or(|e| e != "gram") {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if found.contains_key(name) {
                continue;
            }
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let removable = dir == writable_dir;
            found.insert(
                name.to_string(),
                DiscoveredGram {
                    filename: name.to_string(),
                    size_bytes,
                    path,
                    removable,
                },
            );
        }
    }
    found
}

pub fn resolve_active_gram_name(selected: &str, found: &BTreeMap<String, DiscoveredGram>) -> String {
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

pub fn cancel_active_gram_download() {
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

pub fn delete_local_gram(config_path: &Path, filename: &str) -> Result<(), String> {
    if !is_safe_gram_filename(filename) {
        return Err("非法模型文件名".to_string());
    }
    let target = user_models_dir(config_path).join(filename);
    if !target.is_file() {
        return Err("仅支持删除通过设置中心下载到用户目录的 .gram 文件".to_string());
    }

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

pub fn start_gram_download(
    config_path: &Path,
    filename: &str,
    url: &str,
    approx_bytes: u64,
    on_progress: Option<Arc<dyn Fn() + Send + Sync>>,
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
    if let Some(ref cb) = on_progress {
        cb();
    }

    let models_dir = user_models_dir(config_path);
    let cfg_path = config_path.to_path_buf();
    let fname = filename.to_string();
    let url_owned = url.to_string();

    thread::spawn(move || {
        let notify = || {
            if let Some(ref cb) = on_progress {
                cb();
            }
        };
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
                notify();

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
                                format!(
                                    "下载失败（curl 退出码 {:?}），建议切换镜像源重试",
                                    status.code()
                                )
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
            notify();

            {
                let parsed = GramModel::load(&part_path).map_err(|e| {
                    format!("模型校验失败（下载文件可能损坏或被代理页拦截）: {e}")
                })?;
                if parsed.unit_count() == 0 {
                    return Err("模型校验失败：Double-Array 节点为空".to_string());
                }
            }

            replace_file_with_daemon_unmap(&part_path, &target_path, &cfg_path)?;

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
        drop(st);
        notify();
    });

    Ok(())
}

pub fn save_config_and_reload(cfg: &AppConfig, config_path: &Path) -> Result<bool, String> {
    cfg.save(config_path)
        .map_err(|e| format!("保存配置失败: {e}"))?;
    #[cfg(target_os = "linux")]
    sync_fcitx5_theme_if_installed(&cfg.resolved_theme());
    Ok(send_ipc_request(&DaemonRequest::ReloadConfig).is_some())
}

pub fn load_user_dict(user_dict_path: &Path) -> UserDict {
    if user_dict_path.exists() {
        UserDict::load_tsv(user_dict_path).unwrap_or_default()
    } else {
        UserDict::new()
    }
}

pub fn app_version() -> String {
    if let Ok(v) = env::var("AZPINYIN_BUNDLE_VERSION") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    env!("AZPINYIN_APP_VERSION").to_string()
}

pub fn git_commit() -> &'static str {
    env!("AZPINYIN_GIT_COMMIT")
}

pub fn platform_label() -> String {
    let os = match env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let arch = match env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os} ({arch})")
}

#[derive(Debug, Clone)]
pub struct AboutInfo {
    pub version: String,
    pub git_commit: String,
    pub platform: String,
    pub daemon_online: bool,
    pub config_path: String,
    pub user_dict_path: String,
    pub license: &'static str,
    pub repo_url: &'static str,
}

impl AboutInfo {
    pub fn collect(config_path: &Path, user_dict_path: &Path) -> Self {
        Self {
            version: app_version(),
            git_commit: git_commit().to_string(),
            platform: platform_label(),
            daemon_online: send_ipc_request(&DaemonRequest::Ping).is_some(),
            config_path: config_path.display().to_string(),
            user_dict_path: user_dict_path.display().to_string(),
            license: "MITNC-1.0",
            repo_url: "https://github.com/azraelrabbit/azpinyin",
        }
    }
}

/// On Linux, when the user has a Fcitx5 user data directory, export the current resolved
/// `azpinyin` theme to `~/.local/share/fcitx5/themes/azpinyin/theme.conf` so Fcitx5 classicui
/// can mirror azpinyin's palette without custom Wayland popup windows.
#[cfg(target_os = "linux")]
pub fn sync_fcitx5_theme_if_installed(theme: &Theme) {
    let base = env::var("XDG_DATA_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var("HOME")
                .ok()
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        });
    let Some(xdg_data) = base else {
        return;
    };
    let fcitx_dir = xdg_data.join("fcitx5");
    if !fcitx_dir.is_dir() {
        return;
    }
    let theme_dir = fcitx_dir.join("themes").join("azpinyin");
    if std::fs::create_dir_all(&theme_dir).is_err() {
        return;
    }
    let conf = format!(
        "[Metadata]\n\
Name=azpinyin\n\
Version=1\n\
Author=azpinyin\n\
Description=Synced from azpinyin Settings ({id})\n\
ScaleWithDPI=True\n\
\n\
[InputPanel]\n\
NormalColor={text}\n\
HighlightCandidateColor={hl_text}\n\
EnableBlur=False\n\
FullWidthHighlight=True\n\
HighlightColor={preedit}\n\
HighlightBackgroundColor={bg}\n\
PageButtonAlignment=Last Candidate\n\
\n\
[InputPanel/TextMargin]\n\
Left={px}\n\
Right={px}\n\
Top={py}\n\
Bottom={py}\n\
\n\
[InputPanel/ContentMargin]\n\
Left=6\n\
Right=6\n\
Top=6\n\
Bottom=6\n\
\n\
[InputPanel/Background]\n\
Color={bg}\n\
BorderColor={border}\n\
BorderWidth=1\n\
\n\
[InputPanel/Highlight]\n\
Color={hl_bg}\n\
\n\
[InputPanel/Highlight/HighlightClickMargin]\n\
Left=4\n\
Right=4\n\
Top=4\n\
Bottom=4\n",
        id = theme.id,
        text = theme.text.to_hex(),
        hl_text = theme.highlight_text.to_hex(),
        preedit = theme.preedit_text.to_hex(),
        bg = theme.background.to_hex(),
        border = theme.border.to_hex(),
        hl_bg = theme.highlight_bg.to_hex(),
        px = theme.padding_x.round() as i32,
        py = theme.padding_y.round() as i32,
    );
    let _ = std::fs::write(theme_dir.join("theme.conf"), conf);
}

fn detect_system_http_proxy() -> Option<String> {
    for k in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gram_filename_validation_rejects_traversal() {
        assert!(is_safe_gram_filename("wanxiang-lts-zh-hans.gram"));
        assert!(is_safe_gram_filename("custom_v2.gram"));
        assert!(!is_safe_gram_filename("../evil.gram"));
        assert!(!is_safe_gram_filename("foo/bar.gram"));
        assert!(!is_safe_gram_filename("foo.txt"));
        assert!(!is_safe_gram_filename(""));
    }

    #[test]
    fn config_roundtrip_and_about_metadata_work() {
        let dir = env::temp_dir().join(format!("azpinyin_settings_unit_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg_path = dir.join("config.toml");
        let ud_path = resolve_user_dict_path(&cfg_path);

        let mut cfg = AppConfig::default();
        cfg.page_size = 7;
        cfg.theme_preset = "tokyo_night".to_string();
        cfg.save(&cfg_path).unwrap();

        let loaded = AppConfig::load_or_default(&cfg_path);
        assert_eq!(loaded.page_size, 7);
        assert_eq!(loaded.theme_preset, "tokyo_night");

        let about = AboutInfo::collect(&cfg_path, &ud_path);
        assert!(!about.version.is_empty());
        assert!(!about.git_commit.is_empty());
        assert!(!about.platform.is_empty());
        assert_eq!(about.repo_url, "https://github.com/azraelrabbit/azpinyin");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
