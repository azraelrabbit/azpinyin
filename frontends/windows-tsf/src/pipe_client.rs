use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use azpinyin_proto::{DaemonRequest, DaemonResponse, WINDOWS_PIPE_NAME};
use windows::Win32::Foundation::{HMODULE, MAX_PATH};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;

use crate::DLL_INSTANCE;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const REVIVE_COOLDOWN_MS: u64 = 3_000;

static LAST_REVIVE_MS: AtomicU64 = AtomicU64::new(0);

/// Persistent, auto-reconnecting Windows Named Pipe client with self-healing daemon auto-revive.
/// Never blocks or crashes the host app if `azpinyin-daemon` is offline or restarting.
pub struct PipeClient {
    conn: Option<File>,
}

impl PipeClient {
    pub fn new() -> Self {
        Self { conn: None }
    }

    pub fn send(&mut self, req: &DaemonRequest) -> Option<DaemonResponse> {
        let payload = req.encode_line();

        // Try existing connection first, reconnect once on broken pipe
        for attempt in 0..2 {
            if self.conn.is_none() {
                self.conn = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(WINDOWS_PIPE_NAME)
                    .ok();
                if self.conn.is_none() && attempt == 0 && try_revive_daemon() {
                    thread::sleep(Duration::from_millis(60));
                    self.conn = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(WINDOWS_PIPE_NAME)
                        .ok();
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

/// Silently relaunch `azpinyin-daemon.exe` sitting next to `azpinyin_tsf.dll` if the daemon
/// exited or was killed (rate-limited to once every 3 seconds; fails silently in UWP sandboxes).
fn try_revive_daemon() -> bool {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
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
    Command::new(&daemon_exe)
        .current_dir(dir)
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .is_ok()
}
