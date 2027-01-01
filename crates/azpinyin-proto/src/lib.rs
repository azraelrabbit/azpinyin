/// Lightweight zero-dependency IPC protocol shared between platform shells (Windows TSF / macOS IMKit),
/// `azpinyin-daemon`, candidate popup UI, and `azpinyin-settings` (100% OS-native IPC, zero TCP ports).

pub const WINDOWS_PIPE_NAME: &str = r"\\.\pipe\azpinyin-ipc";
pub const MOD_CTRL: u8 = 1 << 0;
pub const MOD_SHIFT: u8 = 1 << 1;
pub const MOD_ALT: u8 = 1 << 2;
pub const MOD_META: u8 = 1 << 3;

/// Platform-neutral physical control/navigation key codes shared across Windows TSF, macOS IMKit,
/// and future Linux (Fcitx5 / IBus) frontends.
///
/// Design contract (strict control-key vs. text separation):
/// - Values intentionally match Win32 `VK_*` constants so Windows TSF passes `wparam` with zero translation.
/// - Non-Windows frontends (macOS `kVK_*`, Linux XKB keysyms) MUST ONLY map physical control, navigation,
///   modifier, and shortcut keys to this table; all other keys MUST send `vkey::UNKNOWN` (`0`) so printable
///   punctuation/symbols (`'`, `"`, `!`, `%`, `&`, `(`, etc.) travel exclusively through the `ch` text channel
///   and can never collide with control codes (`0x21..=0x2E`).
pub mod vkey {
    pub const UNKNOWN: u16 = 0x00;
    pub const BACKSPACE: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const ENTER: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const CAPS_LOCK: u16 = 0x14;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const PAGE_UP: u16 = 0x21;
    pub const PAGE_DOWN: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2E;
    pub const LEFT_SHIFT: u16 = 0xA0;
    pub const RIGHT_SHIFT: u16 = 0xA1;
    pub const LEFT_CTRL: u16 = 0xA2;
    pub const RIGHT_CTRL: u16 = 0xA3;
    pub const OEM_PLUS: u16 = 0xBB;
    pub const OEM_COMMA: u16 = 0xBC;
    pub const OEM_MINUS: u16 = 0xBD;
    pub const OEM_PERIOD: u16 = 0xBE;
    pub const OEM_4: u16 = 0xDB; // '['
    pub const OEM_6: u16 = 0xDD; // ']'
}

/// Per-user Unix Domain Socket path on macOS / Linux (zero TCP ports).
///
/// - On Linux, prefers `$XDG_RUNTIME_DIR/azpinyin/ipc.sock` (mode `0700` per-UID tmpfs, auto-cleaned
///   on logout and safe against `/tmp` pre-creation) as long as it fits well within Linux `SUN_LEN`.
/// - On macOS (or Linux without `XDG_RUNTIME_DIR`), falls back to `/tmp/azpinyin-<user>.sock`.
pub fn unix_socket_path() -> String {
    #[cfg(target_os = "linux")]
    if let Some(dir) = linux_runtime_dir() {
        let p = format!("{dir}/ipc.sock");
        if p.len() < 96 {
            return p;
        }
    }
    format!("/tmp/azpinyin-{}.sock", safe_unix_user())
}

/// Per-user lock file path on macOS / Linux to guarantee a single active daemon instance.
pub fn unix_lock_path() -> String {
    #[cfg(target_os = "linux")]
    if let Some(dir) = linux_runtime_dir() {
        let p = format!("{dir}/ipc.lock");
        if p.len() < 96 {
            return p;
        }
    }
    format!("/tmp/azpinyin-{}.lock", safe_unix_user())
}

#[cfg(target_os = "linux")]
fn linux_runtime_dir() -> Option<String> {
    let base = std::env::var("XDG_RUNTIME_DIR").ok()?;
    let trimmed = base.trim_end_matches('/');
    if trimmed.is_empty() || !trimmed.starts_with('/') {
        return None;
    }
    Some(format!("{trimmed}/azpinyin"))
}

#[cfg(unix)]
fn unix_pw_username() -> Option<String> {
    use std::ffi::{c_char, CStr};

    #[repr(C)]
    struct PasswdHead {
        pw_name: *const c_char,
    }
    unsafe extern "C" {
        fn getuid() -> u32;
        fn getpwuid(uid: u32) -> *const PasswdHead;
    }
    unsafe {
        let pw = getpwuid(getuid());
        if pw.is_null() || (*pw).pw_name.is_null() {
            return None;
        }
        CStr::from_ptr((*pw).pw_name)
            .to_str()
            .ok()
            .map(|s| s.to_string())
    }
}

fn safe_unix_user() -> String {
    let env_user = std::env::var("USER")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("LOGNAME").ok().filter(|s| !s.is_empty()));
    #[cfg(unix)]
    let user = env_user
        .or_else(unix_pw_username)
        .unwrap_or_else(|| "default".to_string());
    #[cfg(not(unix))]
    let user = env_user.unwrap_or_else(|| "default".to_string());

    let safe_user: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if safe_user.is_empty() {
        "default".to_string()
    } else {
        safe_user
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaretRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateItem {
    pub label: String,
    pub text: String,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupModel {
    pub visible: bool,
    pub preedit: String,
    pub language_badge: String,
    pub punct_badge: String,
    pub candidates: Vec<CandidateItem>,
    pub highlighted: usize,
    pub page: usize,
    pub has_prev_page: bool,
    pub has_next_page: bool,
    pub caret: CaretRect,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThemeModel {
    pub id: String,
    pub layout: String,
    pub font_family: String,
    pub font_size: f32,
    pub preedit_font_size: f32,
    pub corner_radius: f32,
    pub item_radius: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub item_gap: f32,
    pub background: String,
    pub border: String,
    pub text: String,
    pub preedit_text: String,
    pub comment_text: String,
    pub highlight_bg: String,
    pub highlight_text: String,
    pub badge_bg: String,
    pub badge_text: String,
    pub show_preedit_in_popup: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonRequest {
    FocusChange {
        app_id: String,
        window_id: u64,
    },
    Blur,
    /// Read-only probe called during TSF `OnTestKeyDown` / `OnTestKeyUp` (does not mutate engine state).
    TestKey {
        vkey: u16,
        ch: Option<char>,
        mods: u8,
        pressed: bool,
    },
    /// Authoritative key event called during TSF `OnKeyDown` / `OnKeyUp` or macOS IMKit `handle`.
    KeyEvent {
        vkey: u16,
        ch: Option<char>,
        mods: u8,
        pressed: bool,
        caret: CaretRect,
    },
    /// Combined key event + popup snapshot in a single IPC round-trip (used by macOS IMKit / Linux frontends).
    KeyEventWithPopup {
        vkey: u16,
        ch: Option<char>,
        mods: u8,
        pressed: bool,
        caret: CaretRect,
    },
    UpdateCaret(CaretRect),
    /// Preceding text immediately before the caret (up to ~12 chars) for true contextual N-gram/reranker disambiguation.
    SetContext(String),
    /// Notify daemon whether the focused field is a password / secure input box (pauses self-learning).
    SetSecureMode(bool),
    GetPopup,
    GetTheme,
    GetStatus,
    SetThemePreset(String),
    ToggleLanguage,
    TogglePunctuation,
    ToggleTraditional,
    ToggleFullWidth,
    OpenSettings,
    ShowTrayMenu {
        x: i32,
        y: i32,
    },
    ReloadConfig,
    Ping,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DaemonResponse {
    TestResult {
        eat: bool,
    },
    KeyResult {
        handled: bool,
        preedit: String,
        commit_text: Option<String>,
    },
    KeyWithPopup {
        handled: bool,
        preedit: String,
        commit_text: Option<String>,
        popup: PopupModel,
    },
    Popup(PopupModel),
    Theme(ThemeModel),
    Status {
        chinese: bool,
        chinese_punct: bool,
        traditional: bool,
        full_width: bool,
    },
    Ack,
}

impl DaemonRequest {
    pub fn encode_line(&self) -> String {
        match self {
            Self::FocusChange { app_id, window_id } => {
                format!("FOCUS\t{}\t{}\n", wire_esc(app_id), window_id)
            }
            Self::Blur => "BLUR\n".to_string(),
            Self::TestKey {
                vkey,
                ch,
                mods,
                pressed,
            } => format!(
                "TESTKEY\t{}\t{}\t{}\t{}\n",
                vkey,
                ch.map(|c| c as u32).unwrap_or(0),
                mods,
                if *pressed { 1 } else { 0 }
            ),
            Self::KeyEvent {
                vkey,
                ch,
                mods,
                pressed,
                caret,
            } => format!(
                "KEY\t{}\t{}\t{}\t{}\t{},{},{},{}\n",
                vkey,
                ch.map(|c| c as u32).unwrap_or(0),
                mods,
                if *pressed { 1 } else { 0 },
                caret.x,
                caret.y,
                caret.width,
                caret.height
            ),
            Self::KeyEventWithPopup {
                vkey,
                ch,
                mods,
                pressed,
                caret,
            } => format!(
                "KEYP\t{}\t{}\t{}\t{}\t{},{},{},{}\n",
                vkey,
                ch.map(|c| c as u32).unwrap_or(0),
                mods,
                if *pressed { 1 } else { 0 },
                caret.x,
                caret.y,
                caret.width,
                caret.height
            ),
            Self::UpdateCaret(c) => format!("CARET\t{},{},{},{}\n", c.x, c.y, c.width, c.height),
            Self::SetContext(ctx) => format!("CTX\t{}\n", wire_esc(ctx)),
            Self::SetSecureMode(sec) => format!("SECURE\t{}\n", if *sec { 1 } else { 0 }),
            Self::GetPopup => "GETPOPUP\n".to_string(),
            Self::GetTheme => "GETTHEME\n".to_string(),
            Self::GetStatus => "GETSTATUS\n".to_string(),
            Self::SetThemePreset(id) => format!("SETTHEME\t{}\n", wire_esc(id)),
            Self::ToggleLanguage => "TOGGLE_LANG\n".to_string(),
            Self::TogglePunctuation => "TOGGLE_PUNCT\n".to_string(),
            Self::ToggleTraditional => "TOGGLE_TRAD\n".to_string(),
            Self::ToggleFullWidth => "TOGGLE_FULLWIDTH\n".to_string(),
            Self::OpenSettings => "OPEN_SETTINGS\n".to_string(),
            Self::ShowTrayMenu { x, y } => format!("SHOW_MENU\t{x}\t{y}\n"),
            Self::ReloadConfig => "RELOAD\n".to_string(),
            Self::Ping => "PING\n".to_string(),
        }
    }

    pub fn decode_line(line: &str) -> Option<Self> {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.first().copied()? {
            "FOCUS" if parts.len() >= 3 => Some(Self::FocusChange {
                app_id: wire_unesc(parts[1]),
                window_id: parts[2].parse().ok()?,
            }),
            "BLUR" => Some(Self::Blur),
            "TESTKEY" if parts.len() >= 5 => {
                let vkey = parts[1].parse().ok()?;
                let cp: u32 = parts[2].parse().ok()?;
                let ch = if cp == 0 { None } else { char::from_u32(cp) };
                let mods = parts[3].parse().ok()?;
                let pressed = parts[4] == "1";
                Some(Self::TestKey {
                    vkey,
                    ch,
                    mods,
                    pressed,
                })
            }
            "KEY" | "KEYP" if parts.len() >= 6 => {
                let vkey = parts[1].parse().ok()?;
                let cp: u32 = parts[2].parse().ok()?;
                let ch = if cp == 0 { None } else { char::from_u32(cp) };
                let mods = parts[3].parse().ok()?;
                let pressed = parts[4] == "1";
                let caret = parse_caret(parts[5])?;
                if parts[0] == "KEYP" {
                    Some(Self::KeyEventWithPopup {
                        vkey,
                        ch,
                        mods,
                        pressed,
                        caret,
                    })
                } else {
                    Some(Self::KeyEvent {
                        vkey,
                        ch,
                        mods,
                        pressed,
                        caret,
                    })
                }
            }
            "CARET" if parts.len() >= 2 => Some(Self::UpdateCaret(parse_caret(parts[1])?)),
            "CTX" if parts.len() >= 2 => Some(Self::SetContext(wire_unesc(parts[1]))),
            "SECURE" if parts.len() >= 2 => Some(Self::SetSecureMode(parts[1] == "1")),
            "GETPOPUP" => Some(Self::GetPopup),
            "GETTHEME" => Some(Self::GetTheme),
            "GETSTATUS" => Some(Self::GetStatus),
            "SETTHEME" if parts.len() >= 2 => Some(Self::SetThemePreset(wire_unesc(parts[1]))),
            "TOGGLE_LANG" => Some(Self::ToggleLanguage),
            "TOGGLE_PUNCT" => Some(Self::TogglePunctuation),
            "TOGGLE_TRAD" => Some(Self::ToggleTraditional),
            "TOGGLE_FULLWIDTH" => Some(Self::ToggleFullWidth),
            "OPEN_SETTINGS" => Some(Self::OpenSettings),
            "SHOW_MENU" if parts.len() >= 3 => Some(Self::ShowTrayMenu {
                x: parts[1].parse().ok()?,
                y: parts[2].parse().ok()?,
            }),
            "RELOAD" => Some(Self::ReloadConfig),
            "PING" => Some(Self::Ping),
            _ => None,
        }
    }
}

impl DaemonResponse {
    pub fn encode_line(&self) -> String {
        match self {
            Self::TestResult { eat } => format!("TESTRES\t{}\n", if *eat { 1 } else { 0 }),
            Self::KeyResult {
                handled,
                preedit,
                commit_text,
            } => format!(
                "KEYRES\t{}\t{}\t{}\t{}\n",
                if *handled { 1 } else { 0 },
                wire_esc(preedit),
                if commit_text.is_some() { 1 } else { 0 },
                commit_text.as_deref().map(wire_esc).unwrap_or_default()
            ),
            Self::KeyWithPopup {
                handled,
                preedit,
                commit_text,
                popup,
            } => {
                let mut out = format!(
                    "KEYPOP\t{}\t{}\t{}\t{}\t",
                    if *handled { 1 } else { 0 },
                    wire_esc(preedit),
                    if commit_text.is_some() { 1 } else { 0 },
                    commit_text.as_deref().map(wire_esc).unwrap_or_default()
                );
                popup.encode_fields_into(&mut out);
                out.push('\n');
                out
            }
            Self::Popup(model) => model.encode_line(),
            Self::Theme(theme) => theme.encode_line(),
            Self::Status {
                chinese,
                chinese_punct,
                traditional,
                full_width,
            } => format!(
                "STATUS\t{}\t{}\t{}\t{}\n",
                if *chinese { 1 } else { 0 },
                if *chinese_punct { 1 } else { 0 },
                if *traditional { 1 } else { 0 },
                if *full_width { 1 } else { 0 },
            ),
            Self::Ack => "ACK\n".to_string(),
        }
    }

    pub fn decode_line(line: &str) -> Option<Self> {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        if line.starts_with("POPUP\t") {
            return PopupModel::decode_line(line).map(Self::Popup);
        }
        if line.starts_with("THEME\t") {
            return ThemeModel::decode_line(line).map(Self::Theme);
        }
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.first().copied()? {
            "TESTRES" if parts.len() >= 2 => Some(Self::TestResult {
                eat: parts[1] == "1",
            }),
            "KEYRES" if parts.len() >= 5 => Some(Self::KeyResult {
                handled: parts[1] == "1",
                preedit: wire_unesc(parts[2]),
                commit_text: if parts[3] == "1" {
                    Some(wire_unesc(parts[4]))
                } else {
                    None
                },
            }),
            "KEYPOP" if parts.len() >= 14 => {
                let popup = PopupModel::decode_fields(&parts[5..])?;
                Some(Self::KeyWithPopup {
                    handled: parts[1] == "1",
                    preedit: wire_unesc(parts[2]),
                    commit_text: if parts[3] == "1" {
                        Some(wire_unesc(parts[4]))
                    } else {
                        None
                    },
                    popup,
                })
            }
            "STATUS" if parts.len() >= 5 => Some(Self::Status {
                chinese: parts[1] == "1",
                chinese_punct: parts[2] == "1",
                traditional: parts[3] == "1",
                full_width: parts[4] == "1",
            }),
            "ACK" => Some(Self::Ack),
            _ => None,
        }
    }
}

impl PopupModel {
    pub fn hidden() -> Self {
        Self {
            visible: false,
            preedit: String::new(),
            language_badge: "中".to_string(),
            punct_badge: "En".to_string(),
            candidates: Vec::new(),
            highlighted: 0,
            page: 0,
            has_prev_page: false,
            has_next_page: false,
            caret: CaretRect {
                x: 0,
                y: 0,
                width: 1,
                height: 20,
            },
        }
    }

    pub fn encode_line(&self) -> String {
        let mut out = String::from("POPUP\t");
        self.encode_fields_into(&mut out);
        out.push('\n');
        out
    }

    fn encode_fields_into(&self, out: &mut String) {
        use std::fmt::Write as _;
        let _ = write!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{},{},{},{}",
            if self.visible { 1 } else { 0 },
            wire_esc(&self.preedit),
            wire_esc(&self.language_badge),
            wire_esc(&self.punct_badge),
            self.highlighted,
            self.page,
            if self.has_prev_page { 1 } else { 0 },
            if self.has_next_page { 1 } else { 0 },
            self.caret.x,
            self.caret.y,
            self.caret.width,
            self.caret.height
        );
        for c in &self.candidates {
            out.push('\t');
            out.push_str(&wire_esc(&c.label));
            out.push('|');
            out.push_str(&wire_esc(&c.text));
            out.push('|');
            if let Some(cm) = &c.comment {
                out.push_str(&wire_esc(cm));
            }
        }
    }

    pub fn decode_line(line: &str) -> Option<Self> {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 10 || parts[0] != "POPUP" {
            return None;
        }
        Self::decode_fields(&parts[1..])
    }

    fn decode_fields(fields: &[&str]) -> Option<Self> {
        if fields.len() < 9 {
            return None;
        }
        let visible = fields[0] == "1";
        let preedit = wire_unesc(fields[1]);
        let language_badge = wire_unesc(fields[2]);
        let punct_badge = wire_unesc(fields[3]);
        let highlighted = fields[4].parse().ok()?;
        let page = fields[5].parse().ok()?;
        let has_prev_page = fields[6] == "1";
        let has_next_page = fields[7] == "1";
        let caret = parse_caret(fields[8])?;
        let mut candidates = Vec::new();
        for item in &fields[9..] {
            let parts: Vec<&str> = item.splitn(3, '|').collect();
            if parts.len() == 3 {
                let comment = wire_unesc(parts[2]);
                candidates.push(CandidateItem {
                    label: wire_unesc(parts[0]),
                    text: wire_unesc(parts[1]),
                    comment: if comment.is_empty() { None } else { Some(comment) },
                });
            }
        }
        Some(Self {
            visible,
            preedit,
            language_badge,
            punct_badge,
            candidates,
            highlighted,
            page,
            has_prev_page,
            has_next_page,
            caret,
        })
    }
}

impl ThemeModel {
    pub fn encode_line(&self) -> String {
        format!(
            "THEME\t{}\t{}\t{}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            wire_esc(&self.id),
            wire_esc(&self.layout),
            wire_esc(&self.font_family),
            self.font_size,
            self.preedit_font_size,
            self.corner_radius,
            self.item_radius,
            self.padding_x,
            self.padding_y,
            self.item_gap,
            wire_esc(&self.background),
            wire_esc(&self.border),
            wire_esc(&self.text),
            wire_esc(&self.preedit_text),
            wire_esc(&self.comment_text),
            wire_esc(&self.highlight_bg),
            wire_esc(&self.highlight_text),
            wire_esc(&self.badge_bg),
            wire_esc(&self.badge_text),
            if self.show_preedit_in_popup { 1 } else { 0 },
        )
    }

    pub fn decode_line(line: &str) -> Option<Self> {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 20 || parts[0] != "THEME" {
            return None;
        }
        Some(Self {
            id: wire_unesc(parts[1]),
            layout: wire_unesc(parts[2]),
            font_family: wire_unesc(parts[3]),
            font_size: parts[4].parse().ok()?,
            preedit_font_size: parts[5].parse().ok()?,
            corner_radius: parts[6].parse().ok()?,
            item_radius: parts[7].parse().ok()?,
            padding_x: parts[8].parse().ok()?,
            padding_y: parts[9].parse().ok()?,
            item_gap: parts[10].parse().ok()?,
            background: wire_unesc(parts[11]),
            border: wire_unesc(parts[12]),
            text: wire_unesc(parts[13]),
            preedit_text: wire_unesc(parts[14]),
            comment_text: wire_unesc(parts[15]),
            highlight_bg: wire_unesc(parts[16]),
            highlight_text: wire_unesc(parts[17]),
            badge_bg: wire_unesc(parts[18]),
            badge_text: wire_unesc(parts[19]),
            show_preedit_in_popup: parts.get(20).is_some_and(|v| *v == "1"),
        })
    }
}

/// Send a single request to the local daemon over OS-native IPC
/// (Windows Named Pipe or macOS/Linux Unix Domain Socket),
/// returning `None` immediately if the daemon is offline (guarantees host apps never hang).
pub fn send_ipc_request(req: &DaemonRequest) -> Option<DaemonResponse> {
    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        use std::io::{BufRead, BufReader, Write};

        let mut pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .open(WINDOWS_PIPE_NAME)
            .ok()?;
        let payload = req.encode_line();
        pipe.write_all(payload.as_bytes()).ok()?;
        pipe.flush().ok()?;

        let mut reader = BufReader::new(pipe);
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        DaemonResponse::decode_line(&line)
    }
    #[cfg(unix)]
    {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;

        let mut sock = UnixStream::connect(unix_socket_path()).ok()?;
        let payload = req.encode_line();
        sock.write_all(payload.as_bytes()).ok()?;
        sock.flush().ok()?;

        let mut reader = BufReader::new(sock);
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        DaemonResponse::decode_line(&line)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = req;
        None
    }
}

fn parse_caret(s: &str) -> Option<CaretRect> {
    let nums: Vec<i32> = s.split(',').filter_map(|n| n.parse().ok()).collect();
    if nums.len() != 4 {
        return None;
    }
    Some(CaretRect {
        x: nums[0],
        y: nums[1],
        width: nums[2],
        height: nums[3],
    })
}

fn wire_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '|' => out.push_str("\\p"),
            _ => out.push(ch),
        }
    }
    out
}

fn wire_unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('p') => out.push('|'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_request_response_wire_roundtrip() {
        let reqs = [
            DaemonRequest::FocusChange {
                app_id: "Code.exe".to_string(),
                window_id: 123456,
            },
            DaemonRequest::Blur,
            DaemonRequest::TestKey {
                vkey: 0xBE,
                ch: Some('.'),
                mods: MOD_CTRL,
                pressed: true,
            },
            DaemonRequest::KeyEvent {
                vkey: 0x41,
                ch: Some('a'),
                mods: 0,
                pressed: true,
                caret: CaretRect {
                    x: 100,
                    y: 200,
                    width: 2,
                    height: 22,
                },
            },
            DaemonRequest::KeyEventWithPopup {
                vkey: 0x41,
                ch: Some('a'),
                mods: 0,
                pressed: true,
                caret: CaretRect {
                    x: 100,
                    y: 200,
                    width: 2,
                    height: 22,
                },
            },
            DaemonRequest::UpdateCaret(CaretRect {
                x: 10,
                y: 20,
                width: 1,
                height: 18,
            }),
            DaemonRequest::SetSecureMode(true),
            DaemonRequest::GetTheme,
            DaemonRequest::GetStatus,
            DaemonRequest::SetThemePreset("tokyo_night".to_string()),
            DaemonRequest::ToggleLanguage,
            DaemonRequest::TogglePunctuation,
            DaemonRequest::ToggleTraditional,
            DaemonRequest::ToggleFullWidth,
            DaemonRequest::OpenSettings,
            DaemonRequest::ShowTrayMenu { x: 1200, y: 1040 },
            DaemonRequest::ReloadConfig,
            DaemonRequest::Ping,
        ];
        for r in reqs {
            let enc = r.encode_line();
            let dec = DaemonRequest::decode_line(&enc).expect("decode req");
            assert_eq!(r, dec);
        }

        let resps = [
            DaemonResponse::TestResult { eat: true },
            DaemonResponse::KeyResult {
                handled: true,
                preedit: "wo'men".to_string(),
                commit_text: Some("我们".to_string()),
            },
            DaemonResponse::KeyWithPopup {
                handled: true,
                preedit: "wo'men".to_string(),
                commit_text: None,
                popup: PopupModel {
                    visible: true,
                    preedit: "wo'men".to_string(),
                    language_badge: "中".to_string(),
                    punct_badge: "En".to_string(),
                    candidates: vec![CandidateItem {
                        label: "1".to_string(),
                        text: "我们".to_string(),
                        comment: None,
                    }],
                    highlighted: 0,
                    page: 0,
                    has_prev_page: false,
                    has_next_page: false,
                    caret: CaretRect {
                        x: 10,
                        y: 20,
                        width: 2,
                        height: 22,
                    },
                },
            },
            DaemonResponse::Theme(ThemeModel {
                id: "fluent_dark".to_string(),
                layout: "horizontal".to_string(),
                font_family: "PingFang SC".to_string(),
                font_size: 16.0,
                preedit_font_size: 13.5,
                corner_radius: 10.0,
                item_radius: 6.0,
                padding_x: 12.0,
                padding_y: 9.0,
                item_gap: 10.0,
                background: "#1C1E24F5".to_string(),
                border: "#424856DC".to_string(),
                text: "#ECF0F8".to_string(),
                preedit_text: "#8AB4F8".to_string(),
                comment_text: "#8E96A8".to_string(),
                highlight_bg: "#3472E8".to_string(),
                highlight_text: "#FFFFFF".to_string(),
                badge_bg: "#2E3440".to_string(),
                badge_text: "#AECBFA".to_string(),
                show_preedit_in_popup: false,
            }),
            DaemonResponse::Status {
                chinese: true,
                chinese_punct: false,
                traditional: true,
                full_width: true,
            },
            DaemonResponse::Ack,
        ];
        for r in resps {
            let enc = r.encode_line();
            let dec = DaemonResponse::decode_line(&enc).expect("decode resp");
            assert_eq!(r, dec);
        }
    }

    #[test]
    fn popup_wire_roundtrip() {
        let model = PopupModel {
            visible: true,
            preedit: "yong'Rust'xie".to_string(),
            language_badge: "中".to_string(),
            punct_badge: "En".to_string(),
            candidates: vec![
                CandidateItem {
                    label: "1".to_string(),
                    text: "用 Rust 写".to_string(),
                    comment: None,
                },
                CandidateItem {
                    label: "2".to_string(),
                    text: "壹仟元整".to_string(),
                    comment: Some("大写金额".to_string()),
                },
            ],
            highlighted: 0,
            page: 0,
            has_prev_page: false,
            has_next_page: true,
            caret: CaretRect {
                x: 420,
                y: 300,
                width: 2,
                height: 24,
            },
        };
        let encoded = model.encode_line();
        let decoded = PopupModel::decode_line(&encoded).expect("decode popup");
        assert_eq!(model, decoded);
    }
}
