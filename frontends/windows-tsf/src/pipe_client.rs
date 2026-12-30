use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use azpinyin_proto::{DaemonRequest, DaemonResponse, WINDOWS_PIPE_NAME};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HMODULE, MAX_PATH};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::DLL_INSTANCE;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const REVIVE_COOLDOWN_MS: u64 = 2_000;
const RECENT_REVIVE_WINDOW_MS: u64 = 1_500;

static LAST_REVIVE_MS: AtomicU64 = AtomicU64::new(0);

/// Persistent, auto-reconnecting Windows Named Pipe client with self-healing daemon auto-revive.
/// Supports both normal and `uiAccess="true"` signed daemons (`ShellExecuteW` fallback for
/// `ERROR_ELEVATION_REQUIRED`), and never blocks host apps when the daemon cannot be spawned.
pub struct PipeClient {
    conn: Option<File>,
}

impl PipeClient {
    pub fn new() -> Self {
        Self { conn: None }
    }

    /// Standard request used for interactive typing (`TestKey` / `KeyEvent`) and explicit actions.
    /// If the daemon is cold-starting or offline, launches it (including `uiAccess="true"` via
    /// `ShellExecuteW`) and polls briefly in 15ms steps (up to 360ms) so the very first keystroke
    /// succeeds cleanly after login/reboot.
    pub fn send(&mut self, req: &DaemonRequest) -> Option<DaemonResponse> {
        self.send_inner(req, true, true)
    }

    /// Non-blocking request used on `ActivateEx` / `FocusChange` / taskbar status sync:
    /// never sleeps on the host UI thread; if offline, kicks off a background revive thread so
    /// `azpinyin-daemon.exe` is ready before the first keystroke.
    pub fn send_fast(&mut self, req: &DaemonRequest) -> Option<DaemonResponse> {
        self.send_inner(req, true, false)
    }

    /// Fire-and-forget request only when already connected (used for `Blur` / `Deactivate` so
    /// losing focus never spawns a daemon).
    pub fn send_if_connected(&mut self, req: &DaemonRequest) -> Option<DaemonResponse> {
        if self.conn.is_none() {
            return None;
        }
        self.send_inner(req, false, false)
    }

    fn send_inner(
        &mut self,
        req: &DaemonRequest,
        allow_revive: bool,
        allow_wait: bool,
    ) -> Option<DaemonResponse> {
        let payload = req.encode_line();

        // Try existing connection first, reconnect once on broken pipe
        for attempt in 0..2 {
            if self.conn.is_none() {
                self.conn = open_daemon_pipe();
                if self.conn.is_none() && attempt == 0 && allow_revive {
                    if allow_wait {
                        let launched = try_revive_daemon();
                        if launched || was_revived_recently() {
                            for _ in 0..24 {
                                thread::sleep(Duration::from_millis(15));
                                if let Some(f) = open_daemon_pipe() {
                                    self.conn = Some(f);
                                    break;
                                }
                            }
                        }
                    } else {
                        spawn_revive_async();
                        return None;
                    }
                }
            }
            let Some(file) = self.conn.as_mut() else {
                return None;
            };
            if file.write_all(payload.as_bytes()).is_err() || file.flush().is_err() {
                self.conn = None;
                continue;
            }
            let mut reader = BufReader::new(file);
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(n) if n > 0 => {
                    return DaemonResponse::decode_line(&line);
                }
                _ => {
                    self.conn = None;
                }
            }
        }
        None
    }

    pub fn disconnect(&mut self) {
        self.conn = None;
    }
}

fn open_daemon_pipe() -> Option<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(WINDOWS_PIPE_NAME)
        .ok()
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn was_revived_recently() -> bool {
    let prev = LAST_REVIVE_MS.load(Ordering::Relaxed);
    prev != 0 && now_epoch_ms().saturating_sub(prev) < RECENT_REVIVE_WINDOW_MS
}

fn spawn_revive_async() {
    if was_revived_recently() {
        return;
    }
    let _ = thread::Builder::new()
        .name("azpinyin-revive".to_string())
        .spawn(|| {
            let _ = try_revive_daemon();
        });
}

fn to_wide_z(p: &Path) -> Vec<u16> {
    OsStr::new(p).encode_wide().chain(Some(0)).collect()
}

/// Silently relaunch `azpinyin-daemon.exe` sitting next to `azpinyin_tsf.dll` if the daemon
/// hasn't started yet or was killed (rate-limited to once every 2 seconds).
/// Falls back to `ShellExecuteW` when `CreateProcessW` returns `ERROR_ELEVATION_REQUIRED (740)`
/// for signed `uiAccess="true"` builds; fails silently inside locked-down UWP sandboxes.
fn try_revive_daemon() -> bool {
    let now_ms = now_epoch_ms();
    let prev = LAST_REVIVE_MS.load(Ordering::Relaxed);
    if now_ms.saturating_sub(prev) < REVIVE_COOLDOWN_MS {
        return false;
    }
    if LAST_REVIVE_MS
        .compare_exchange(prev, now_ms, Ordering::SeqCst, Ordering::Relaxed)
        .is_err()
    {
        return false;
    }

    let raw_inst = DLL_INSTANCE.load(Ordering::SeqCst);
    let hmod = HMODULE(raw_inst as *mut _);
    let mut buf = vec![0u16; MAX_PATH as usize * 2];
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
    if len == 0 {
        return false;
    }
    let dll_path = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
    let Some(dir) = dll_path.parent() else {
        return false;
    };
    let daemon_exe = dir.join("azpinyin-daemon.exe");
    if !daemon_exe.is_file() {
        return false;
    }
    if Command::new(&daemon_exe)
        .current_dir(dir)
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .is_ok()
    {
        return true;
    }

    // Signed `uiAccess="true"` executables cannot be spawned directly via `CreateProcessW`
    // from a non-uiAccess process (`ERROR_ELEVATION_REQUIRED` / 740); `ShellExecuteW` routes
    // through Windows AppInfo and launches them cleanly without UAC.
    let exe_w = to_wide_z(&daemon_exe);
    let dir_w = to_wide_z(dir);
    let res = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR(dir_w.as_ptr()),
            SW_HIDE,
        )
    };
    (res.0 as isize) > 32
}
