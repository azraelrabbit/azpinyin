/// Lightweight zero-dependency IPC protocol shared between platform shells (Windows TSF / macOS IMKit),
/// `azpinyin-daemon`, candidate popup UI, and `azpinyin-settings` (100% OS-native IPC, zero TCP ports).

pub const WINDOWS_PIPE_NAME: &str = r"\\.\pipe\azpinyin-ipc";
pub const MOD_CTRL: u8 = 1 << 0;
pub const MOD_SHIFT: u8 = 1 << 1;
pub const MOD_ALT: u8 = 1 << 2;
pub const MOD_META: u8 = 1 << 3;

/// Per-user Unix Domain Socket path on macOS / Linux (zero TCP ports).
pub fn unix_socket_path() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "default".to_string());
    let safe_user: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    format!("/tmp/azpinyin-{}.sock", if safe_user.is_empty() { "default" } else { &safe_user })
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
    /// Authoritative key event called during TSF `OnKeyDown` / `OnKeyUp`.
    KeyEvent {
        vkey: u16,
        ch: Option<char>,
        mods: u8,
        pressed: bool,
        caret: CaretRect,
    },
    UpdateCaret(CaretRect),
    /// Preceding text immediately before the caret (up to ~12 chars) for true contextual N-gram/reranker disambiguation.
    SetContext(String),
    GetPopup,
    ReloadConfig,
    Ping,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonResponse {
    TestResult {
        eat: bool,
    },
    KeyResult {
        handled: bool,
        preedit: String,
        commit_text: Option<String>,
    },
    Popup(PopupModel),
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
            Self::UpdateCaret(c) => format!("CARET\t{},{},{},{}\n", c.x, c.y, c.width, c.height),
            Self::SetContext(ctx) => format!("CTX\t{}\n", wire_esc(ctx)),
            Self::GetPopup => "GETPOPUP\n".to_string(),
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
            "KEY" if parts.len() >= 6 => {
                let vkey = parts[1].parse().ok()?;
                let cp: u32 = parts[2].parse().ok()?;
                let ch = if cp == 0 { None } else { char::from_u32(cp) };
                let mods = parts[3].parse().ok()?;
                let pressed = parts[4] == "1";
                let caret = parse_caret(parts[5])?;
                Some(Self::KeyEvent {
                    vkey,
                    ch,
                    mods,
                    pressed,
                    caret,
                })
            }
            "CARET" if parts.len() >= 2 => Some(Self::UpdateCaret(parse_caret(parts[1])?)),
            "CTX" if parts.len() >= 2 => Some(Self::SetContext(wire_unesc(parts[1]))),
            "GETPOPUP" => Some(Self::GetPopup),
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
            Self::Popup(model) => model.encode_line(),
            Self::Ack => "ACK\n".to_string(),
        }
    }

    pub fn decode_line(line: &str) -> Option<Self> {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        if line.starts_with("POPUP\t") {
            return PopupModel::decode_line(line).map(Self::Popup);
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
        let mut out = format!(
            "POPUP\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{},{},{},{}",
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
        out.push('\n');
        out
    }

    pub fn decode_line(line: &str) -> Option<Self> {
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 10 || parts[0] != "POPUP" {
            return None;
        }
        let visible = parts[1] == "1";
        let preedit = wire_unesc(parts[2]);
        let language_badge = wire_unesc(parts[3]);
        let punct_badge = wire_unesc(parts[4]);
        let highlighted = parts[5].parse().ok()?;
        let page = parts[6].parse().ok()?;
        let has_prev_page = parts[7] == "1";
        let has_next_page = parts[8] == "1";
        let caret = parse_caret(parts[9])?;
        let mut candidates = Vec::new();
        for item in &parts[10..] {
            let fields: Vec<&str> = item.splitn(3, '|').collect();
            if fields.len() == 3 {
                let comment = wire_unesc(fields[2]);
                candidates.push(CandidateItem {
                    label: wire_unesc(fields[0]),
                    text: wire_unesc(fields[1]),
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
            DaemonRequest::UpdateCaret(CaretRect {
                x: 10,
                y: 20,
                width: 1,
                height: 18,
            }),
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
