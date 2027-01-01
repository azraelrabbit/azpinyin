#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod tray;

use std::env;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
#[cfg(windows)]
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use azpinyin_config::{AppConfig, Theme};
use azpinyin_core::{
    Engine, KeyCode, KeyEvent, LanguageMode, Modifiers, PunctuationMode, UiSnapshot,
};
use azpinyin_lm::seed::build_seed_lexicon;
use azpinyin_lm::{GramModel, Lexicon, UserDict};
use azpinyin_proto::{
    vkey, CandidateItem, CaretRect, DaemonRequest, DaemonResponse, PopupModel, ThemeModel, MOD_ALT,
    MOD_CTRL, MOD_META, MOD_SHIFT,
};

#[allow(dead_code)]
#[derive(Debug)]
enum UiCommand {
    Update(PopupModel),
    FlashStatus(PopupModel, Duration),
    Hide,
    SetTheme(Theme),
    HotkeyToggleLanguage,
    OpenSettings,
    ShowTrayMenu(i32, i32),
}

/// Lock-free flags shared with the Windows low-level keyboard hook (WH_KEYBOARD_LL) so Ctrl+Space
/// is captured BEFORE Windows 00000010 / VS Code / Windows Terminal whenever azpinyin is active.
static ACTIVE_TSF_HWND: AtomicU64 = AtomicU64::new(0);
static CTRL_SPACE_ENABLED: AtomicBool = AtomicBool::new(true);
static ENGINE_COMPOSING: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static UI_THREAD_ID: AtomicU32 = AtomicU32::new(0);
#[cfg(not(windows))]
#[allow(dead_code)]
static UI_THREAD_ID: AtomicU32 = AtomicU32::new(0);

#[cfg(windows)]
const WM_AZPINYIN_WAKE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

/// Thin wrapper around `mpsc::Sender<UiCommand>` that immediately wakes the Windows UI message loop
/// via `PostThreadMessageW` (< 0.1 ms latency, eliminating the old 4–15 ms timer-poll sleep).
#[derive(Clone)]
struct UiSender {
    tx: Sender<UiCommand>,
}

impl UiSender {
    fn new(tx: Sender<UiCommand>) -> Self {
        Self { tx }
    }

    fn send(&self, cmd: UiCommand) -> Result<(), mpsc::SendError<UiCommand>> {
        let res = self.tx.send(cmd);
        #[cfg(windows)]
        if res.is_ok() {
            let tid = UI_THREAD_ID.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        tid,
                        WM_AZPINYIN_WAKE,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
        }
        res
    }
}

/// Coalescing asynchronous background writer for `user_dict.tsv`.
/// Keeps `File::sync_all()` (`F_FULLFSYNC` on macOS APFS, which can block 20–120 ms) completely
/// off the synchronous Space-commit keystroke hot path while preserving atomic crash safety.
struct AsyncUserDictSaver {
    slot: Arc<(Mutex<(Option<UserDict>, bool)>, Condvar)>,
}

impl AsyncUserDictSaver {
    fn spawn(path: PathBuf) -> Self {
        let slot = Arc::new((Mutex::new((None::<UserDict>, false)), Condvar::new()));
        let bg = Arc::clone(&slot);
        let _ = thread::Builder::new()
            .name("userdict-saver".to_string())
            .spawn(move || {
                let (lock, cvar) = &*bg;
                loop {
                    let next = {
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.0.is_none() && !guard.1 {
                            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        let taken = guard.0.take();
                        let done = guard.1;
                        (taken, done)
                    };
                    if let Some(dict) = next.0 {
                        let _ = dict.save_tsv(&path);
                    }
                    if next.1 {
                        break;
                    }
                }
            });
        Self { slot }
    }

    fn schedule(&self, dict: UserDict) {
        let (lock, cvar) = &*self.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 = Some(dict);
        cvar.notify_one();
    }
}

impl Drop for AsyncUserDictSaver {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.1 = true;
        cvar.notify_one();
    }
}

struct DaemonState {
    engine: Engine,
    config_path: PathBuf,
    user_dict_path: PathBuf,
    user_dict_saver: Option<AsyncUserDictSaver>,
    cli_gram_arg: Option<PathBuf>,
    active_gram_sig: Option<(PathBuf, u64, u128)>,
    current_theme: Theme,
    pending_toast: Option<PopupModel>,
    last_caret: CaretRect,
    commits_since_save: usize,
    ui_tx: UiSender,
}

impl DaemonState {
    fn handle_request(&mut self, req: DaemonRequest) -> DaemonResponse {
        match req {
            DaemonRequest::Ping => DaemonResponse::Ack,
            DaemonRequest::FocusChange { app_id, window_id } => {
                let snap = self.engine.on_focus_change(&app_id, window_id);
                self.pending_toast = None;
                ACTIVE_TSF_HWND.store(window_id, Ordering::Relaxed);
                ENGINE_COMPOSING.store(false, Ordering::Relaxed);
                println!(
                    "[daemon] focus -> {} (hwnd={:#x}, mode={:?}/{:?})",
                    app_id, window_id, snap.state.language, snap.state.punctuation
                );
                let _ = self.ui_tx.send(UiCommand::Hide);
                DaemonResponse::Ack
            }
            DaemonRequest::Blur => {
                self.engine.clear_composition();
                self.pending_toast = None;
                ACTIVE_TSF_HWND.store(0, Ordering::Relaxed);
                ENGINE_COMPOSING.store(false, Ordering::Relaxed);
                let _ = self.ui_tx.send(UiCommand::Hide);
                DaemonResponse::Ack
            }
            DaemonRequest::UpdateCaret(caret) => {
                self.last_caret = caret;
                if self.engine.is_composing() {
                    let popup = snapshot_to_popup(&self.engine.snapshot(), caret);
                    let _ = self.ui_tx.send(UiCommand::Update(popup));
                }
                DaemonResponse::Ack
            }
            DaemonRequest::SetContext(ctx) => {
                self.engine.set_external_context(&ctx);
                DaemonResponse::Ack
            }
            DaemonRequest::SetSecureMode(sec) => {
                self.engine.set_secure_mode(sec);
                DaemonResponse::Ack
            }
            DaemonRequest::GetPopup => {
                if self.engine.is_composing() {
                    self.pending_toast = None;
                    let popup = snapshot_to_popup(&self.engine.snapshot(), self.last_caret);
                    DaemonResponse::Popup(popup)
                } else if let Some(toast) = self.pending_toast.take() {
                    DaemonResponse::Popup(toast)
                } else {
                    let popup = snapshot_to_popup(&self.engine.snapshot(), self.last_caret);
                    DaemonResponse::Popup(popup)
                }
            }
            DaemonRequest::GetTheme => DaemonResponse::Theme(theme_to_model(&self.current_theme)),
            DaemonRequest::GetStatus => {
                let st = self.engine.state_mgr.current();
                DaemonResponse::Status {
                    chinese: st.language == LanguageMode::Chinese,
                    chinese_punct: st.punctuation == PunctuationMode::Chinese,
                    traditional: st.traditional,
                    full_width: st.full_width,
                }
            }
            DaemonRequest::SetThemePreset(preset_id) => {
                let mut cfg = AppConfig::load_or_default(&self.config_path);
                cfg.theme_preset = preset_id;
                cfg.custom_background = None;
                cfg.custom_highlight_bg = None;
                cfg.custom_text = None;
                let _ = cfg.save(&self.config_path);
                cfg.apply_to_engine(&mut self.engine);
                CTRL_SPACE_ENABLED.store(cfg.toggle_lang_ctrl_space, Ordering::Relaxed);
                let theme = cfg.resolved_theme();
                self.current_theme = theme.clone();
                let _ = self.ui_tx.send(UiCommand::SetTheme(theme));
                DaemonResponse::Ack
            }
            DaemonRequest::ToggleLanguage => {
                self.engine.clear_composition();
                self.engine.state_mgr.toggle_language();
                ENGINE_COMPOSING.store(false, Ordering::Relaxed);
                let snap = self.engine.snapshot();
                println!(
                    "[daemon] toggle lang -> {:?} / {:?}",
                    snap.state.language, snap.state.punctuation
                );
                let status = mode_toast_popup(&snap, self.last_caret);
                self.pending_toast = Some(status.clone());
                let _ = self
                    .ui_tx
                    .send(UiCommand::FlashStatus(status, Duration::from_millis(850)));
                DaemonResponse::Ack
            }
            DaemonRequest::TogglePunctuation => {
                self.engine.state_mgr.toggle_punctuation();
                let snap = self.engine.snapshot();
                println!(
                    "[daemon] toggle punct -> {:?} / {:?}",
                    snap.state.language, snap.state.punctuation
                );
                let status = mode_toast_popup(&snap, self.last_caret);
                self.pending_toast = Some(status.clone());
                let _ = self
                    .ui_tx
                    .send(UiCommand::FlashStatus(status, Duration::from_millis(850)));
                DaemonResponse::Ack
            }
            DaemonRequest::ToggleTraditional => {
                self.engine.state_mgr.toggle_traditional();
                let snap = self.engine.snapshot();
                println!(
                    "[daemon] toggle trad -> traditional={}",
                    snap.state.traditional
                );
                let status = mode_toast_popup(&snap, self.last_caret);
                self.pending_toast = Some(status.clone());
                let _ = self
                    .ui_tx
                    .send(UiCommand::FlashStatus(status, Duration::from_millis(850)));
                DaemonResponse::Ack
            }
            DaemonRequest::ToggleFullWidth => {
                self.engine.state_mgr.toggle_full_width();
                let snap = self.engine.snapshot();
                println!(
                    "[daemon] toggle fullwidth -> full_width={}",
                    snap.state.full_width
                );
                let status = mode_toast_popup(&snap, self.last_caret);
                self.pending_toast = Some(status.clone());
                let _ = self
                    .ui_tx
                    .send(UiCommand::FlashStatus(status, Duration::from_millis(850)));
                DaemonResponse::Ack
            }
            DaemonRequest::OpenSettings => {
                #[cfg(windows)]
                {
                    let _ = self.ui_tx.send(UiCommand::OpenSettings);
                }
                #[cfg(target_os = "linux")]
                {
                    spawn_linux_settings(&self.config_path);
                }
                DaemonResponse::Ack
            }
            DaemonRequest::ShowTrayMenu { x, y } => {
                let _ = self.ui_tx.send(UiCommand::ShowTrayMenu(x, y));
                DaemonResponse::Ack
            }
            DaemonRequest::ReloadConfig => {
                let cfg = AppConfig::load_or_default(&self.config_path);
                cfg.apply_to_engine(&mut self.engine);
                CTRL_SPACE_ENABLED.store(cfg.toggle_lang_ctrl_space, Ordering::Relaxed);
                if self.user_dict_path.exists() {
                    if let Ok(ud) = UserDict::load_tsv(&self.user_dict_path) {
                        self.engine.user_dict = ud;
                    }
                } else {
                    self.engine.user_dict = UserDict::new();
                }

                // Hot-swap `.gram` model if selection or underlying file changed (zero-copy mmap, < 1 ms)
                let next_gram = resolve_gram_model_path(
                    self.cli_gram_arg.as_deref(),
                    &cfg.gram_model,
                    &self.config_path,
                );
                let next_sig = next_gram.as_deref().and_then(file_signature);
                if next_sig != self.active_gram_sig {
                    // Release old mmap handle first so Windows can safely overwrite/delete replaced models
                    self.engine.set_gram(None);
                    if let Some(p) = next_gram {
                        let tg = Instant::now();
                        match GramModel::load(&p) {
                            Ok(g) => {
                                println!(
                                    "[daemon] Switched gram -> {} ({} DA units) in {:.1} ms",
                                    p.display(),
                                    g.unit_count(),
                                    tg.elapsed().as_secs_f64() * 1000.0
                                );
                                self.engine.set_gram(Some(g));
                                self.active_gram_sig = next_sig;
                            }
                            Err(e) => {
                                eprintln!("[daemon] Failed to load {}: {e}", p.display());
                                self.active_gram_sig = None;
                            }
                        }
                    } else {
                        println!("[daemon] Gram model disabled / unloaded");
                        self.active_gram_sig = None;
                    }
                }

                let theme = cfg.resolved_theme();
                self.current_theme = theme.clone();
                let _ = self.ui_tx.send(UiCommand::SetTheme(theme));
                DaemonResponse::Ack
            }
            DaemonRequest::TestKey {
                vkey,
                ch,
                mods,
                pressed,
            } => {
                // Undo the immediately-preceding self-learning boost if user hits Backspace right after commit
                if vkey == 0x08 && pressed && mods == 0 && !self.engine.is_composing() {
                    let _ = self.engine.on_idle_backspace();
                }
                let Some(ev) = translate_vkey(vkey, ch, mods, pressed) else {
                    if pressed && !self.engine.is_composing() {
                        self.engine.note_idle_passthrough_key(ch);
                    }
                    return DaemonResponse::TestResult { eat: false };
                };
                let eat = self.engine.would_handle_key(ev);
                if pressed && !eat && !self.engine.is_composing() {
                    let eff_ch = ch.or_else(|| {
                        if mods == 0 && (0x30..=0x39).contains(&vkey) {
                            Some((vkey as u8) as char)
                        } else {
                            None
                        }
                    });
                    self.engine.note_idle_passthrough_key(eff_ch);
                }
                DaemonResponse::TestResult { eat }
            }
            DaemonRequest::KeyEvent {
                vkey,
                ch,
                mods,
                pressed,
                caret,
            } => self.process_key_request(vkey, ch, mods, pressed, caret, false),
            DaemonRequest::KeyEventWithPopup {
                vkey,
                ch,
                mods,
                pressed,
                caret,
            } => self.process_key_request(vkey, ch, mods, pressed, caret, true),
        }
    }

    fn process_key_request(
        &mut self,
        vkey: u16,
        ch: Option<char>,
        mods: u8,
        pressed: bool,
        caret: CaretRect,
        include_popup: bool,
    ) -> DaemonResponse {
        let wrap_response = |handled: bool,
                             preedit: String,
                             commit_text: Option<String>,
                             popup: PopupModel| {
            if include_popup {
                DaemonResponse::KeyWithPopup {
                    handled,
                    preedit,
                    commit_text,
                    popup,
                }
            } else {
                DaemonResponse::KeyResult {
                    handled,
                    preedit,
                    commit_text,
                }
            }
        };

        if caret.width > 0 || caret.height > 0 || caret.x != 0 || caret.y != 0 {
            self.last_caret = caret;
        }
        // Undo immediately-preceding self-learning boost on idle Backspace (needed on macOS IMKit which skips TestKey)
        if vkey == 0x08 && pressed && mods == 0 && !self.engine.is_composing() {
            let _ = self.engine.on_idle_backspace();
        }
        let Some(ev) = translate_vkey(vkey, ch, mods, pressed) else {
            return wrap_response(false, String::new(), None, PopupModel::hidden());
        };

        // Solo Ctrl+Shift chord release sent from TSF / IMKit triggers ToggleLanguage cleanly
        // without conflicting with Shift+letter/symbol or macOS system Ctrl+Space.
        if !pressed
            && mods == (MOD_CTRL | MOD_SHIFT)
            && matches!(
                ev.code,
                KeyCode::LeftShift
                    | KeyCode::RightShift
                    | KeyCode::LeftCtrl
                    | KeyCode::RightCtrl
            )
        {
            if let Some(action) = self.engine.keymap.ctrl_shift_action {
                let prev_state = self.engine.state_mgr.current();
                let out = self.engine.trigger_action(action);
                let next_state = out.snapshot.state;
                let popup = if next_state != prev_state {
                    let status = mode_toast_popup(&out.snapshot, self.last_caret);
                    if !include_popup {
                        self.pending_toast = Some(status.clone());
                    } else {
                        self.pending_toast = None;
                    }
                    let _ = self
                        .ui_tx
                        .send(UiCommand::FlashStatus(status.clone(), Duration::from_millis(850)));
                    status
                } else {
                    self.pending_toast = None;
                    let _ = self.ui_tx.send(UiCommand::Hide);
                    PopupModel::hidden()
                };
                return wrap_response(true, out.snapshot.preedit, out.commit_text, popup);
            }
            return wrap_response(false, String::new(), None, PopupModel::hidden());
        }

        // Solo Shift/Ctrl-tap release sent from TSF / IMKit triggers ToggleLanguage cleanly
        if !pressed
            && matches!(
                ev.code,
                KeyCode::LeftShift
                    | KeyCode::RightShift
                    | KeyCode::LeftCtrl
                    | KeyCode::RightCtrl
            )
        {
            if self.engine.keymap.tap_modifier_bindings.contains_key(&ev.code) {
                let prev_state = self.engine.state_mgr.current();
                let _ = self.engine.process_key(KeyEvent {
                    code: ev.code,
                    modifiers: Modifiers::NONE,
                    pressed: true,
                });
                let out = self.engine.process_key(KeyEvent {
                    code: ev.code,
                    modifiers: Modifiers::NONE,
                    pressed: false,
                });
                let next_state = out.snapshot.state;
                let popup = if next_state != prev_state {
                    let status = mode_toast_popup(&out.snapshot, self.last_caret);
                    if !include_popup {
                        self.pending_toast = Some(status.clone());
                    } else {
                        self.pending_toast = None;
                    }
                    let _ = self
                        .ui_tx
                        .send(UiCommand::FlashStatus(status.clone(), Duration::from_millis(850)));
                    status
                } else {
                    self.pending_toast = None;
                    let _ = self.ui_tx.send(UiCommand::Hide);
                    PopupModel::hidden()
                };
                return wrap_response(true, out.snapshot.preedit, out.commit_text, popup);
            }
            return wrap_response(false, String::new(), None, PopupModel::hidden());
        }

        let prev_state = self.engine.state_mgr.current();
        let out = self.engine.process_key(ev);
        if pressed && !out.handled && !self.engine.is_composing() {
            let eff_ch = ch.or_else(|| {
                if mods == 0 && (0x30..=0x39).contains(&vkey) {
                    Some((vkey as u8) as char)
                } else {
                    None
                }
            });
            self.engine.note_idle_passthrough_key(eff_ch);
        }
        if out.commit_text.is_some() {
            self.commits_since_save += 1;
            if self.commits_since_save >= 5 {
                if let Some(ref saver) = self.user_dict_saver {
                    saver.schedule(self.engine.user_dict.clone());
                } else {
                    let _ = self.engine.user_dict.save_tsv(&self.user_dict_path);
                }
                self.commits_since_save = 0;
            }
        }

        ENGINE_COMPOSING.store(out.snapshot.is_composing, Ordering::Relaxed);
        let popup = if out.snapshot.is_composing {
            self.pending_toast = None;
            let p = snapshot_to_popup(&out.snapshot, self.last_caret);
            let _ = self.ui_tx.send(UiCommand::Update(p.clone()));
            p
        } else if out.snapshot.state != prev_state {
            println!(
                "[daemon] mode -> {:?} / {:?}",
                out.snapshot.state.language, out.snapshot.state.punctuation
            );
            let status = mode_toast_popup(&out.snapshot, self.last_caret);
            if !include_popup {
                self.pending_toast = Some(status.clone());
            } else {
                self.pending_toast = None;
            }
            let _ = self
                .ui_tx
                .send(UiCommand::FlashStatus(status.clone(), Duration::from_millis(850)));
            status
        } else {
            self.pending_toast = None;
            let _ = self.ui_tx.send(UiCommand::Hide);
            let (lang, punct) = state_badges(&out.snapshot);
            PopupModel {
                visible: false,
                language_badge: lang,
                punct_badge: punct,
                ..PopupModel::hidden()
            }
        };

        wrap_response(out.handled, out.snapshot.preedit, out.commit_text, popup)
    }
}

fn theme_to_model(t: &Theme) -> ThemeModel {
    ThemeModel {
        id: t.id.clone(),
        layout: t.layout.as_str().to_string(),
        font_family: t.font_family.clone(),
        font_size: t.font_size,
        preedit_font_size: t.preedit_font_size,
        corner_radius: t.corner_radius,
        item_radius: t.item_radius,
        padding_x: t.padding_x,
        padding_y: t.padding_y,
        item_gap: t.item_gap,
        background: t.background.to_hex(),
        border: t.border.to_hex(),
        text: t.text.to_hex(),
        preedit_text: t.preedit_text.to_hex(),
        comment_text: t.comment_text.to_hex(),
        highlight_bg: t.highlight_bg.to_hex(),
        highlight_text: t.highlight_text.to_hex(),
        badge_bg: t.badge_bg.to_hex(),
        badge_text: t.badge_text.to_hex(),
        show_preedit_in_popup: t.show_preedit_in_popup,
    }
}

fn state_badges(snap: &UiSnapshot) -> (String, String) {
    let lang = match snap.state.language {
        LanguageMode::Chinese if snap.state.traditional => "繁",
        LanguageMode::Chinese => "中",
        LanguageMode::English => "英",
    };
    let punct = match (snap.state.punctuation, snap.state.full_width) {
        (PunctuationMode::Chinese, true) => "中标·全",
        (PunctuationMode::Chinese, false) => "中标",
        (PunctuationMode::English, true) => "En·全",
        (PunctuationMode::English, false) => "En",
    };
    (lang.to_string(), punct.to_string())
}

fn mode_toast_popup(snap: &UiSnapshot, caret: CaretRect) -> PopupModel {
    let (lang, punct) = state_badges(snap);
    let mut label = match snap.state.language {
        LanguageMode::Chinese => {
            let script = if snap.state.traditional {
                "繁体中文"
            } else {
                "简体中文"
            };
            let p = match snap.state.punctuation {
                PunctuationMode::English => "英文标点",
                PunctuationMode::Chinese => "中文标点",
            };
            format!("{script} · {p}")
        }
        LanguageMode::English => "English".to_string(),
    };
    if snap.state.full_width {
        label.push_str(" · 全角");
    }
    PopupModel {
        visible: true,
        preedit: label,
        language_badge: lang,
        punct_badge: punct,
        candidates: Vec::new(),
        highlighted: 0,
        page: 0,
        has_prev_page: false,
        has_next_page: false,
        caret,
    }
}

fn snapshot_to_popup(snap: &UiSnapshot, caret: CaretRect) -> PopupModel {
    let (lang, punct) = state_badges(snap);
    let candidates = snap
        .page_candidates
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let label = if snap.vmode_alpha_select && i < 9 {
                ((b'a' + i as u8) as char).to_string()
            } else {
                (i + 1).to_string()
            };
            CandidateItem {
                label,
                text: c.text.clone(),
                comment: c.comment.clone(),
            }
        })
        .collect();
    let has_prev_page = snap.page > 0;
    let has_next_page = (snap.page + 1) * snap.page_size < snap.total_candidates;

    PopupModel {
        visible: snap.is_composing,
        preedit: snap.preedit.clone(),
        language_badge: lang,
        punct_badge: punct,
        candidates,
        highlighted: snap.highlighted_in_page,
        page: snap.page,
        has_prev_page,
        has_next_page,
        caret,
    }
}

fn translate_vkey(vk: u16, ch: Option<char>, mods_bits: u8, pressed: bool) -> Option<KeyEvent> {
    let modifiers = Modifiers {
        ctrl: (mods_bits & MOD_CTRL) != 0,
        shift: (mods_bits & MOD_SHIFT) != 0,
        alt: (mods_bits & MOD_ALT) != 0,
        meta: (mods_bits & MOD_META) != 0,
    };

    // Exclude ASCII C0/DEL, C1 controls (0x80..=0x9F), and macOS NSEvent function-key PUA (0xF700..=0xF8FF)
    let printable_ch = ch.filter(|&c| {
        let u = c as u32;
        u >= 0x20 && u != 0x7F && !(0x80..=0x9F).contains(&u) && !(0xF700..=0xF8FF).contains(&u)
    });

    // Strict separation between physical control keys (`vk != vkey::UNKNOWN`) and text characters (`ch`).
    // Unmapped/unknown physical keys pass `vk == vkey::UNKNOWN` (0) and are resolved solely via `printable_ch`.
    let code = if vk != vkey::UNKNOWN {
        match vk {
            vkey::BACKSPACE => KeyCode::Backspace,
            vkey::TAB => KeyCode::Tab,
            vkey::ENTER => KeyCode::Enter,
            vkey::CAPS_LOCK => KeyCode::CapsLock,
            vkey::ESCAPE => KeyCode::Escape,
            vkey::SPACE => KeyCode::Space,
            vkey::PAGE_UP => KeyCode::PageUp,
            vkey::PAGE_DOWN => KeyCode::PageDown,
            vkey::END | vkey::HOME => return None, // Pass through to host app, never treat as text
            vkey::LEFT => KeyCode::Left,
            vkey::UP => KeyCode::Up,
            vkey::RIGHT => KeyCode::Right,
            vkey::DOWN => KeyCode::Down,
            vkey::DELETE => KeyCode::Delete,
            vkey::LEFT_SHIFT | vkey::SHIFT => KeyCode::LeftShift,
            vkey::RIGHT_SHIFT => KeyCode::RightShift,
            vkey::LEFT_CTRL | vkey::CONTROL => KeyCode::LeftCtrl,
            vkey::RIGHT_CTRL => KeyCode::RightCtrl,
            vkey::OEM_COMMA if !modifiers.shift => KeyCode::Comma,
            vkey::OEM_PERIOD if !modifiers.shift => KeyCode::Period,
            vkey::OEM_MINUS if !modifiers.shift => KeyCode::Minus,
            vkey::OEM_PLUS if !modifiers.shift => KeyCode::Equal,
            vkey::OEM_4 if !modifiers.shift => KeyCode::LeftBracket,
            vkey::OEM_6 if !modifiers.shift => KeyCode::RightBracket,
            _ => translate_text_or_shortcut(vk, printable_ch, modifiers)?,
        }
    } else {
        translate_text_or_shortcut(vkey::UNKNOWN, printable_ch, modifiers)?
    };

    Some(KeyEvent {
        code,
        modifiers,
        pressed,
    })
}

fn translate_text_or_shortcut(
    vkey: u16,
    printable_ch: Option<char>,
    modifiers: Modifiers,
) -> Option<KeyCode> {
    // When Ctrl/Alt/Meta is held, OS text APIs often emit control bytes (< 0x20),
    // e.g. Ctrl+Shift+F -> 0x06. Prefer physical A-Z / 0-9 VK so global shortcuts match reliably.
    if modifiers.ctrl || modifiers.alt || modifiers.meta {
        if (0x41..=0x5A).contains(&vkey) {
            Some(KeyCode::Char(((vkey as u8) as char).to_ascii_lowercase()))
        } else if (0x30..=0x39).contains(&vkey) {
            Some(KeyCode::Char((vkey as u8) as char))
        } else {
            printable_ch.map(|c| KeyCode::Char(c.to_ascii_lowercase()))
        }
    } else if let Some(c) = printable_ch {
        // Printable text channel takes strict precedence over physical key codes so symbols like
        // `'`, `!`, `"`, `%`, `&`, `(` can never collide with navigation/control VK_* constants.
        Some(KeyCode::Char(c))
    } else if (0x41..=0x5A).contains(&vkey) {
        let c = (vkey as u8) as char;
        Some(KeyCode::Char(if modifiers.shift {
            c
        } else {
            c.to_ascii_lowercase()
        }))
    } else if (0x30..=0x39).contains(&vkey) && !modifiers.shift {
        Some(KeyCode::Char((vkey as u8) as char))
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn macos_home_dir() -> Option<PathBuf> {
    if let Ok(h) = env::var("HOME") {
        if !h.is_empty() {
            return Some(PathBuf::from(h));
        }
    }
    use std::ffi::{c_char, CStr};
    #[repr(C)]
    struct Passwd {
        pw_name: *const c_char,
        pw_passwd: *const c_char,
        pw_uid: u32,
        pw_gid: u32,
        pw_change: isize,
        pw_class: *const c_char,
        pw_gecos: *const c_char,
        pw_dir: *const c_char,
        pw_shell: *const c_char,
        pw_expire: isize,
    }
    unsafe extern "C" {
        fn getuid() -> u32;
        fn getpwuid(uid: u32) -> *const Passwd;
    }
    unsafe {
        let pw = getpwuid(getuid());
        if pw.is_null() || (*pw).pw_dir.is_null() {
            return None;
        }
        CStr::from_ptr((*pw).pw_dir)
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }
}

fn macos_app_support_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos_home_dir().map(|h| h.join("Library").join("Application Support").join("azpinyin"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

fn is_installed_on_macos() -> bool {
    #[cfg(target_os = "macos")]
    {
        if let Ok(exe) = env::current_exe() {
            let s = exe.to_string_lossy();
            return !s.contains("/target/debug/") && !s.contains("/target/release/");
        }
        false
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn linux_home_dir() -> Option<PathBuf> {
    env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(target_os = "linux")]
fn linux_config_dir() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Some(PathBuf::from(xdg).join("azpinyin"));
        }
    }
    linux_home_dir().map(|h| h.join(".config").join("azpinyin"))
}

#[cfg(target_os = "linux")]
fn linux_data_dir() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return Some(PathBuf::from(xdg).join("azpinyin"));
        }
    }
    linux_home_dir().map(|h| h.join(".local").join("share").join("azpinyin"))
}

fn is_installed_on_linux() -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(exe) = env::current_exe() {
            let s = exe.to_string_lossy();
            return !s.contains("/target/debug/") && !s.contains("/target/release/");
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn spawn_linux_settings(config_path: &Path) {
    use std::process::{Command, Stdio};
    let exe_path = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("azpinyin-settings")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("azpinyin-settings"));
    let _ = Command::new(exe_path)
        .arg("--config")
        .arg(config_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn resolve_data_file(cli_opt: Option<PathBuf>, default_rel: &str) -> PathBuf {
    if let Some(p) = cli_opt {
        return p;
    }
    let rel = PathBuf::from(default_rel);
    if rel.exists() {
        return rel;
    }
    #[cfg(target_os = "linux")]
    {
        let stripped = default_rel.strip_prefix("data/").unwrap_or(default_rel);
        if let Ok(override_dir) = env::var("AZPINYIN_DATA_DIR") {
            let d = PathBuf::from(override_dir);
            for cand in [d.join(stripped), d.join(default_rel)] {
                if cand.exists() {
                    return cand;
                }
            }
        }
        if let Some(user_data) = linux_data_dir() {
            for cand in [user_data.join(stripped), user_data.join(default_rel)] {
                if cand.exists() {
                    return cand;
                }
            }
        }
        for sys_base in ["/usr/local/share/azpinyin", "/usr/share/azpinyin"] {
            let d = PathBuf::from(sys_base);
            for cand in [d.join(stripped), d.join(default_rel)] {
                if cand.exists() {
                    return cand;
                }
            }
        }
    }
    if let Ok(exe) = env::current_exe() {
        let mut dir = exe.parent();
        let mut fallback_dir_match: Option<PathBuf> = None;
        for _ in 0..4 {
            let Some(d) = dir else {
                break;
            };
            let cand = d.join(default_rel);
            if cand.exists() {
                return cand;
            }
            if fallback_dir_match.is_none() && cand.parent().is_some_and(|p| p.exists()) {
                fallback_dir_match = Some(cand);
            }
            dir = d.parent();
        }
        if let Some(app_sup) = macos_app_support_dir() {
            let cand = app_sup.join(default_rel);
            if cand.exists() {
                return cand;
            }
        }
        if let Some(cand) = fallback_dir_match {
            return cand;
        }
    }
    if let Some(app_sup) = macos_app_support_dir() {
        let cand = app_sup.join(default_rel);
        if cand.exists() {
            return cand;
        }
    }
    rel
}

fn is_installed_under_program_files() -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let lower = exe.to_string_lossy().to_ascii_lowercase();
    lower.contains("\\program files\\") || lower.contains("\\program files (x86)\\")
}

fn file_signature(path: &Path) -> Option<(PathBuf, u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((path.to_path_buf(), meta.len(), mtime))
}

fn candidate_gram_dirs(config_path: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // 1. User-writable models directory next to config.toml (%APPDATA%\azpinyin\models or ~/Library/Application Support/azpinyin/models)
    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            dirs.push(parent.join("models"));
            dirs.push(parent.join("raw"));
        }
    }
    // 2. Installed / workspace bundled `data/raw`
    let bundled = resolve_data_file(None, "data/raw");
    if !dirs.contains(&bundled) {
        dirs.push(bundled);
    }
    if let Some(app_sup) = macos_app_support_dir() {
        let m = app_sup.join("models");
        if !dirs.contains(&m) {
            dirs.push(m);
        }
        let r = app_sup.join("data").join("raw");
        if !dirs.contains(&r) {
            dirs.push(r);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(user_data) = linux_data_dir() {
            for cand in [user_data.join("models"), user_data.join("raw"), user_data.join("data").join("raw")] {
                if !dirs.contains(&cand) {
                    dirs.push(cand);
                }
            }
        }
        for sys_base in ["/usr/local/share/azpinyin", "/usr/share/azpinyin"] {
            let base = PathBuf::from(sys_base);
            for cand in [base.join("models"), base.join("raw"), base.join("data").join("raw")] {
                if !dirs.contains(&cand) {
                    dirs.push(cand);
                }
            }
        }
    }
    dirs
}

fn resolve_gram_model_path(
    cli_opt: Option<&Path>,
    setting: &str,
    config_path: &Path,
) -> Option<PathBuf> {
    if let Some(p) = cli_opt {
        return p.exists().then(|| p.to_path_buf());
    }
    let trimmed = setting.trim();
    if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("off") {
        return None;
    }

    let dirs = candidate_gram_dirs(config_path);
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        for preferred in ["wanxiang-lts-zh-hans.gram", "zh-hans-t-essay-bgw.gram"] {
            for dir in &dirs {
                let cand = dir.join(preferred);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
        for dir in &dirs {
            if let Ok(rd) = std::fs::read_dir(dir) {
                let mut grams: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "gram"))
                    .collect();
                grams.sort();
                if let Some(first) = grams.into_iter().next() {
                    return Some(first);
                }
            }
        }
        return None;
    }

    let direct = PathBuf::from(trimmed);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct);
    }
    for dir in &dirs {
        let cand = dir.join(trimmed);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn resolve_user_file(cli_opt: Option<PathBuf>, filename: &str) -> PathBuf {
    if let Some(p) = cli_opt {
        return p;
    }
    if is_installed_under_program_files() {
        if let Ok(appdata) = env::var("APPDATA") {
            let dir = PathBuf::from(appdata).join("azpinyin");
            let _ = std::fs::create_dir_all(&dir);
            return dir.join(filename);
        }
    }
    if is_installed_on_macos() {
        if let Some(dir) = macos_app_support_dir() {
            let _ = std::fs::create_dir_all(&dir);
            return dir.join(filename);
        }
    }
    if is_installed_on_linux() {
        #[cfg(target_os = "linux")]
        {
            let target_dir = if filename == "config.toml" {
                linux_config_dir()
            } else {
                linux_data_dir()
            };
            if let Some(dir) = target_dir {
                let _ = std::fs::create_dir_all(&dir);
                return dir.join(filename);
            }
        }
    }
    resolve_data_file(None, &format!("data/{filename}"))
}

#[cfg(windows)]
fn acquire_single_instance_guard() -> Option<isize> {
    use std::ffi::c_void;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *const c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }
    let name: Vec<u16> = "Local\\azpinyin-daemon-singleton\0"
        .encode_utf16()
        .collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return Some(0);
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        return None;
    }
    Some(handle as isize)
}

#[cfg(unix)]
fn acquire_unix_single_instance_guard() -> Option<std::fs::File> {
    use std::fs::OpenOptions;
    use std::os::unix::io::AsRawFd;

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }

    let lock_path = azpinyin_proto::unix_lock_path();
    if let Some(parent) = Path::new(&lock_path).parent() {
        if !parent.as_os_str().is_empty() && parent != Path::new("/tmp") {
            let _ = std::fs::create_dir_all(parent);
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()?;
    let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
    if rc != 0 {
        return None;
    }
    Some(file)
}

fn main() {
    #[cfg(windows)]
    let _instance_guard = match acquire_single_instance_guard() {
        Some(h) => h,
        None => return,
    };
    #[cfg(unix)]
    let _instance_guard = match acquire_unix_single_instance_guard() {
        Some(f) => f,
        None => {
            eprintln!("[daemon] Another azpinyin-daemon instance is already running, exiting.");
            return;
        }
    };

    let args: Vec<String> = env::args().skip(1).collect();
    let mut dict_arg = None;
    let mut gram_arg = None;
    let mut config_arg = None;
    let mut user_dict_arg = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dict" if i + 1 < args.len() => {
                i += 1;
                dict_arg = Some(PathBuf::from(&args[i]));
            }
            "--gram" if i + 1 < args.len() => {
                i += 1;
                gram_arg = Some(PathBuf::from(&args[i]));
            }
            "--config" if i + 1 < args.len() => {
                i += 1;
                config_arg = Some(PathBuf::from(&args[i]));
            }
            "--user-dict" if i + 1 < args.len() => {
                i += 1;
                user_dict_arg = Some(PathBuf::from(&args[i]));
            }
            _ => {}
        }
        i += 1;
    }

    let dict_path = resolve_data_file(dict_arg, "data/azpinyin.azdict");
    let config_path = resolve_user_file(config_arg, "config.toml");
    let user_dict_path = resolve_user_file(user_dict_arg, "user_dict.tsv");
    let cfg = AppConfig::load_or_default(&config_path);
    let gram_path = resolve_gram_model_path(gram_arg.as_deref(), &cfg.gram_model, &config_path);

    let t0 = Instant::now();
    let lex = if dict_path.exists() {
        match Lexicon::load_binary(&dict_path) {
            Ok(l) => {
                println!(
                    "[daemon] Loaded {} ({} words) in {:.1} ms",
                    dict_path.display(),
                    l.word_count(),
                    t0.elapsed().as_secs_f64() * 1000.0
                );
                l
            }
            Err(e) => {
                eprintln!("[daemon] Failed to load {}: {e}, falling back to seed", dict_path.display());
                build_seed_lexicon()
            }
        }
    } else {
        println!("[daemon] {} not found, using built-in seed lexicon", dict_path.display());
        build_seed_lexicon()
    };

    let mut active_gram_sig = None;
    let gram = if let Some(ref gp) = gram_path {
        let tg = Instant::now();
        match GramModel::load(gp) {
            Ok(g) => {
                println!(
                    "[daemon] Loaded {} ({} DA units) in {:.1} ms",
                    gp.display(),
                    g.unit_count(),
                    tg.elapsed().as_secs_f64() * 1000.0
                );
                active_gram_sig = file_signature(gp);
                Some(g)
            }
            Err(e) => {
                eprintln!("[daemon] Failed to load {}: {e}", gp.display());
                None
            }
        }
    } else {
        None
    };

    let user_dict = if user_dict_path.exists() {
        UserDict::load_tsv(&user_dict_path).unwrap_or_default()
    } else {
        UserDict::new()
    };

    println!(
        "[daemon] Config: {} (default={:?}, punct={:?}, scope={:?}, gram={})",
        config_path.display(),
        cfg.default_language,
        cfg.default_punctuation,
        cfg.state_scope,
        cfg.gram_model
    );
    let initial_theme = cfg.resolved_theme();
    let mut engine = Engine::with_gram(lex, gram, user_dict);
    cfg.apply_to_engine(&mut engine);
    CTRL_SPACE_ENABLED.store(cfg.toggle_lang_ctrl_space, Ordering::Relaxed);

    let (raw_ui_tx, ui_rx) = mpsc::channel::<UiCommand>();
    let ui_tx = UiSender::new(raw_ui_tx);
    let hook_ui_tx = ui_tx.clone();
    let user_dict_saver = Some(AsyncUserDictSaver::spawn(user_dict_path.clone()));
    let state = Arc::new(Mutex::new(DaemonState {
        engine,
        config_path,
        user_dict_path,
        user_dict_saver,
        cli_gram_arg: gram_arg,
        active_gram_sig,
        current_theme: initial_theme.clone(),
        pending_toast: None,
        last_caret: CaretRect::default(),
        commits_since_save: 0,
        ui_tx,
    }));

    #[cfg(windows)]
    {
        let pipe_state = Arc::clone(&state);
        thread::spawn(move || {
            win_pipe::run_pipe_server(pipe_state);
        });
        run_windows_ui_loop(initial_theme, ui_rx, hook_ui_tx, state);
    }

    #[cfg(unix)]
    {
        let _ = (initial_theme, ui_rx, hook_ui_tx);
        unix_ipc::run_unix_socket_server(state);
    }
}

#[cfg(windows)]
static HOOK_TX: std::sync::OnceLock<Mutex<Option<UiSender>>> = std::sync::OnceLock::new();

#[cfg(windows)]
unsafe extern "system" fn ctrl_space_ll_hook(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, KBDLLHOOKSTRUCT, WM_KEYDOWN,
    };

    if code >= 0 && wparam.0 as u32 == WM_KEYDOWN {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if kb.vkCode == VK_SPACE.0 as u32 && CTRL_SPACE_ENABLED.load(Ordering::Relaxed) {
            let active = ACTIVE_TSF_HWND.load(Ordering::Relaxed);
            if active != 0 && !ENGINE_COMPOSING.load(Ordering::Relaxed) {
                let fg = unsafe { GetForegroundWindow() }.0 as u64;
                if fg == active {
                    let ctrl = (unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;
                    let shift = (unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0;
                    let alt = (unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000) != 0;
                    let win = ((unsafe { GetAsyncKeyState(VK_LWIN.0 as i32) }
                        | unsafe { GetAsyncKeyState(VK_RWIN.0 as i32) })
                        as u16
                        & 0x8000)
                        != 0;
                    if ctrl && !shift && !alt && !win {
                        if let Some(lock) = HOOK_TX.get() {
                            if let Ok(guard) = lock.lock() {
                                if let Some(tx) = guard.as_ref() {
                                    let _ = tx.send(UiCommand::HotkeyToggleLanguage);
                                }
                            }
                        }
                        return LRESULT(1);
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(windows)]
fn run_windows_ui_loop(
    initial_theme: Theme,
    ui_rx: Receiver<UiCommand>,
    hook_ui_tx: UiSender,
    state: Arc<Mutex<DaemonState>>,
) {
    use azpinyin_ui_win::PopupAction;
    use tray::{SystemTray, TrayAction, TrayStatus};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, MsgWaitForMultipleObjectsEx, SetWindowsHookExW, UnhookWindowsHookEx,
        MWMO_INPUTAVAILABLE, QS_ALLINPUT, WH_KEYBOARD_LL,
    };

    let snapshot_tray_status = |st: &Arc<Mutex<DaemonState>>| -> TrayStatus {
        st.lock()
            .map(|g| {
                let s = g.engine.state_mgr.current();
                TrayStatus {
                    chinese: s.language == LanguageMode::Chinese,
                    chinese_punct: s.punctuation == PunctuationMode::Chinese,
                    traditional: s.traditional,
                    full_width: s.full_width,
                    theme_preset: g.current_theme.id.clone(),
                }
            })
            .unwrap_or_default()
    };

    let mut popup = azpinyin_ui_win::CandidatePopup::new(initial_theme)
        .expect("failed to create Direct2D candidate popup");
    let mut tray_icon = SystemTray::new(snapshot_tray_status(&state)).ok();

    let _ = HOOK_TX.set(Mutex::new(Some(hook_ui_tx)));
    let kb_hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ctrl_space_ll_hook), None, 0) }.ok();
    // Publish UI_THREAD_ID only after CreateWindowExW has initialized this thread's Win32 message queue.
    UI_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Release);

    println!(
        "[daemon] Ready on Named Pipe {} (Direct2D UI + Taskbar Menu Host + Ctrl+Space hook active)",
        azpinyin_proto::WINDOWS_PIPE_NAME
    );

    let mut toast_deadline: Option<Instant> = None;

    loop {
        // Pump Win32 messages BEFORE draining `ui_rx` so a `WM_AZPINYIN_WAKE` posted right after
        // `ui_rx.try_recv()` returns Empty is never consumed before `MsgWaitForMultipleObjectsEx`.
        popup.pump_messages();

        while let Ok(cmd) = ui_rx.try_recv() {
            match cmd {
                UiCommand::Update(model) => {
                    toast_deadline = None;
                    popup.update(&model);
                }
                UiCommand::FlashStatus(model, dur) => {
                    popup.update(&model);
                    toast_deadline = Some(Instant::now() + dur);
                }
                UiCommand::Hide => {
                    toast_deadline = None;
                    popup.hide();
                }
                UiCommand::SetTheme(theme) => {
                    let _ = popup.set_theme(theme);
                }
                UiCommand::OpenSettings => {
                    spawn_native_settings(&state);
                }
                UiCommand::ShowTrayMenu(x, y) => {
                    if let Some(t) = tray_icon.as_mut() {
                        t.update_status(snapshot_tray_status(&state));
                        t.show_menu_at(x, y);
                    }
                }
                UiCommand::HotkeyToggleLanguage => {
                    if let Ok(mut guard) = state.lock() {
                        let new_state = guard.engine.state_mgr.toggle_language();
                        println!(
                            "[daemon] Ctrl+Space -> {:?} / {:?}",
                            new_state.language, new_state.punctuation
                        );
                        let mut caret = guard.last_caret;
                        if caret.x == 0 && caret.y == 0 {
                            let mut pt = POINT::default();
                            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                                caret = CaretRect {
                                    x: pt.x,
                                    y: pt.y,
                                    width: 2,
                                    height: 22,
                                };
                            }
                        }
                        let snap = guard.engine.snapshot();
                        let status = mode_toast_popup(&snap, caret);
                        popup.update(&status);
                        toast_deadline = Some(Instant::now() + Duration::from_millis(850));
                    }
                }
            }
        }
        if let Some(deadline) = toast_deadline {
            if Instant::now() >= deadline {
                toast_deadline = None;
                popup.hide();
            }
        }

        // Forward zero-focus-steal mouse clicks on candidate items / pager arrows via synthetic VK
        for act in popup.drain_actions() {
            match act {
                PopupAction::SelectCandidate(slot) if slot < 9 => {
                    let use_alpha = state
                        .lock()
                        .map(|g| g.engine.vmode_uses_alpha_select())
                        .unwrap_or(false);
                    let vk = if use_alpha {
                        (b'A' + slot as u8) as u16
                    } else {
                        (b'1' + slot as u8) as u16
                    };
                    send_synthetic_vk(vk);
                }
                PopupAction::PagePrev => send_synthetic_vk(0x21), // VK_PRIOR (PageUp)
                PopupAction::PageNext => send_synthetic_vk(0x22), // VK_NEXT (PageDown)
                _ => {}
            }
        }

        if let Some(t) = tray_icon.as_mut() {
            for act in t.drain_actions() {
                match act {
                    TrayAction::OpenSettings => spawn_native_settings(&state),
                    TrayAction::ToggleLanguage
                    | TrayAction::ToggleTraditional
                    | TrayAction::TogglePunctuation
                    | TrayAction::ToggleFullWidth => {
                        let req = match act {
                            TrayAction::ToggleLanguage => DaemonRequest::ToggleLanguage,
                            TrayAction::ToggleTraditional => DaemonRequest::ToggleTraditional,
                            TrayAction::TogglePunctuation => DaemonRequest::TogglePunctuation,
                            TrayAction::ToggleFullWidth => DaemonRequest::ToggleFullWidth,
                            _ => unreachable!(),
                        };
                        if let Ok(mut guard) = state.lock() {
                            if guard.last_caret.x == 0 && guard.last_caret.y == 0 {
                                let mut pt = POINT::default();
                                if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                                    guard.last_caret = CaretRect {
                                        x: pt.x,
                                        y: pt.y,
                                        width: 2,
                                        height: 22,
                                    };
                                }
                            }
                            let _ = guard.handle_request(req);
                        }
                    }
                    TrayAction::SetThemePreset(preset_id) => {
                        if let Ok(mut guard) = state.lock() {
                            let _ = guard.handle_request(DaemonRequest::SetThemePreset(
                                preset_id.to_string(),
                            ));
                        }
                    }
                    TrayAction::ReloadConfig => {
                        if let Ok(mut guard) = state.lock() {
                            let _ = guard.handle_request(DaemonRequest::ReloadConfig);
                        }
                    }
                    TrayAction::Quit => {
                        if let Ok(guard) = state.lock() {
                            let _ = guard.engine.user_dict.save_tsv(&guard.user_dict_path);
                        }
                        if let Some(h) = kb_hook {
                            let _ = unsafe { UnhookWindowsHookEx(h) };
                        }
                        UI_THREAD_ID.store(0, Ordering::Release);
                        drop(tray_icon);
                        return;
                    }
                }
            }
        }

        // Event-driven sleep: wakes in < 0.1 ms on any UiCommand (`PostThreadMessageW`),
        // mouse click, keyboard hook, or tray message; wakes precisely at `toast_deadline` to hide Mode Toast.
        let wait_ms: u32 = if let Some(deadline) = toast_deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            rem.as_millis().min(1000) as u32
        } else {
            5000
        };
        if wait_ms > 0 {
            unsafe {
                let _ = MsgWaitForMultipleObjectsEx(None, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
}

#[cfg(windows)]
fn spawn_native_settings(state: &Arc<Mutex<DaemonState>>) {
    let cfg_path = state
        .lock()
        .map(|g| g.config_path.clone())
        .unwrap_or_else(|_| PathBuf::from("data/config.toml"));
    let exe_path = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("azpinyin-settings.exe")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("azpinyin-settings.exe"));
    let _ = Command::new(exe_path).arg("--config").arg(cfg_path).spawn();
}

#[cfg(windows)]
fn send_synthetic_vk(vk: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(unix)]
mod unix_ipc {
    use std::fs;
    use std::io::{BufRead, BufReader, ErrorKind, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use azpinyin_proto::{unix_socket_path, DaemonRequest, DaemonResponse};

    use super::DaemonState;

    static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

    extern "C" fn handle_shutdown_signal(_sig: i32) {
        SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
    }

    fn install_signal_handlers() {
        const SIGHUP: i32 = 1;
        const SIGINT: i32 = 2;
        const SIGTERM: i32 = 15;
        const SIGPIPE: i32 = 13;
        const SIG_IGN: usize = 1;
        unsafe extern "C" {
            fn signal(sig: i32, handler: usize) -> usize;
        }
        unsafe {
            signal(SIGPIPE, SIG_IGN);
            signal(SIGHUP, handle_shutdown_signal as *const () as usize);
            signal(SIGINT, handle_shutdown_signal as *const () as usize);
            signal(SIGTERM, handle_shutdown_signal as *const () as usize);
        }
    }

    /// Pre-warm `AzPinyin.app` in the background right at login (macOS LaunchAgent startup) so
    /// Gatekeeper/amfid scan, dyld closure, and `IMKServer` registration complete before the user
    /// ever switches to azpinyin — eliminating the 2–4s first-switch freeze after login/reboot.
    /// Note: strictly uses `open -g` (background) and NEVER `-j` (`--hide`), which would suppress
    /// the candidate NSPanel.
    #[cfg(target_os = "macos")]
    fn prewarm_macos_imkit() {
        use std::path::PathBuf;
        use std::process::{Command, Stdio};

        let already_running = Command::new("/usr/bin/pgrep")
            .args(["-x", "AzPinyin"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if already_running {
            return;
        }

        let mut candidates = Vec::new();
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                candidates.push(PathBuf::from(home).join("Library/Input Methods/AzPinyin.app"));
            }
        }
        candidates.push(PathBuf::from("/Library/Input Methods/AzPinyin.app"));

        if let Some(app_path) = candidates.into_iter().find(|p| p.is_dir()) {
            let _ = Command::new("/usr/bin/open")
                .arg("-g")
                .arg(&app_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }

    pub fn run_unix_socket_server(state: Arc<Mutex<DaemonState>>) {
        install_signal_handlers();

        let sock_path = unix_socket_path();
        if let Some(parent) = std::path::Path::new(&sock_path).parent() {
            if !parent.as_os_str().is_empty() && parent != std::path::Path::new("/tmp") {
                let _ = fs::create_dir_all(parent);
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
        let _ = fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).expect("bind unix domain socket");
        let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
        let _ = listener.set_nonblocking(true);
        println!("[daemon] Ready on Unix Domain Socket {sock_path} (mode 0600)");

        #[cfg(target_os = "macos")]
        {
            thread::spawn(prewarm_macos_imkit);
        }

        use std::os::unix::io::AsRawFd;

        #[repr(C)]
        struct PollFd {
            fd: i32,
            events: i16,
            revents: i16,
        }
        #[cfg(target_os = "macos")]
        type NfdsT = u32;
        #[cfg(not(target_os = "macos"))]
        type NfdsT = usize;
        const POLLIN: i16 = 0x0001;
        unsafe extern "C" {
            fn poll(fds: *mut PollFd, nfds: NfdsT, timeout: i32) -> i32;
        }

        let listen_fd = listener.as_raw_fd();
        while !SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
            let mut pfd = PollFd {
                fd: listen_fd,
                events: POLLIN,
                revents: 0,
            };
            let prc = unsafe { poll(&mut pfd, 1, 100) };
            if prc <= 0 {
                continue;
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let st = Arc::clone(&state);
                    thread::spawn(move || handle_unix_client(stream, st));
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => {
                    continue;
                }
                Err(e) => {
                    eprintln!("[daemon] Unix accept error: {e}");
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }

        // Graceful exit: persist self-learned user dictionary and clean up socket
        if let Ok(guard) = state.lock() {
            let _ = guard.engine.user_dict.save_tsv(&guard.user_dict_path);
        }
        let _ = fs::remove_file(&sock_path);
        println!("[daemon] Shutdown complete.");
    }

    fn handle_unix_client(mut stream: UnixStream, state: Arc<Mutex<DaemonState>>) {
        let Ok(cloned) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        let mut line = String::new();
        while let Ok(n) = reader.read_line(&mut line) {
            if n == 0 {
                break;
            }
            if let Some(req) = DaemonRequest::decode_line(&line) {
                let resp = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.handle_request(req)
                }))
                .unwrap_or_else(|_| {
                    eprintln!("[daemon] Recovered from panic while handling Unix IPC request");
                    DaemonResponse::Ack
                });
                let out = resp.encode_line();
                if stream.write_all(out.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
            }
            line.clear();
        }
    }
}

#[cfg(windows)]
mod win_pipe {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use azpinyin_proto::{DaemonRequest, WINDOWS_PIPE_NAME};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
        INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    use super::DaemonState;

    /// SDDL allowing Everyone (WD) + ALL APPLICATION PACKAGES (AC / UWP / Terminal)
    /// + ALL RESTRICTED APPLICATION PACKAGES (S-1-15-2-2 / Win11 SearchHost / StartMenu LPAC) + Low Integrity (LW).
    const PIPE_SDDL: PCWSTR =
        w!("D:(A;;GRGW;;;WD)(A;;GRGW;;;AC)(A;;GRGW;;;S-1-15-2-2)S:(ML;;NW;;;LW)");

    pub fn run_pipe_server(state: Arc<Mutex<DaemonState>>) {
        let pipe_name: Vec<u16> = OsStr::new(WINDOWS_PIPE_NAME)
            .encode_wide()
            .chain(Some(0))
            .collect();

        loop {
            let handle = create_pipe_instance(&pipe_name);
            if handle == INVALID_HANDLE_VALUE {
                eprintln!("[daemon] CreateNamedPipeW failed, retrying...");
                thread::sleep(std::time::Duration::from_millis(500));
                continue;
            }

            let connected = unsafe { ConnectNamedPipe(handle, None) }.is_ok()
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;

            if !connected {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                continue;
            }

            let client_state = Arc::clone(&state);
            let raw_handle = handle.0 as usize;
            thread::spawn(move || {
                handle_client(HANDLE(raw_handle as *mut _), client_state);
            });
        }
    }

    fn create_pipe_instance(pipe_name: &[u16]) -> HANDLE {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let has_sd = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PIPE_SDDL,
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .is_ok()
        };

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: if has_sd { sd.0 } else { std::ptr::null_mut() },
            bInheritHandle: false.into(),
        };

        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                8192,
                8192,
                0,
                if has_sd { Some(&sa) } else { None },
            )
        };

        if has_sd && !sd.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(sd.0)));
            }
        }

        handle
    }

    fn handle_client(handle: HANDLE, state: Arc<Mutex<DaemonState>>) {
        let mut buf = [0u8; 4096];
        let mut pending = String::new();

        loop {
            let mut bytes_read = 0u32;
            let ok = unsafe { ReadFile(handle, Some(&mut buf), Some(&mut bytes_read), None) }.is_ok();
            if !ok || bytes_read == 0 {
                break;
            }
            pending.push_str(&String::from_utf8_lossy(&buf[..bytes_read as usize]));

            while let Some(nl) = pending.find('\n') {
                let line: String = pending.drain(..=nl).collect();
                if let Some(req) = DaemonRequest::decode_line(&line) {
                    let resp = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.handle_request(req)
                    }))
                    .unwrap_or_else(|_| {
                        eprintln!("[daemon] Recovered from panic while handling IPC request");
                        azpinyin_proto::DaemonResponse::Ack
                    });
                    let out = resp.encode_line();
                    let mut written = 0u32;
                    let _ = unsafe {
                        WriteFile(handle, Some(out.as_bytes()), Some(&mut written), None)
                    };
                }
            }
        }

        unsafe {
            let _ = DisconnectNamedPipe(handle);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_state_handles_focus_keys_and_reload() {
        let (tx, rx) = mpsc::channel();
        let engine = Engine::new(build_seed_lexicon(), UserDict::new());
        let mut st = DaemonState {
            engine,
            config_path: PathBuf::from("nonexistent.toml"),
            user_dict_path: std::env::temp_dir().join("azpinyin_daemon_test_ud.tsv"),
            user_dict_saver: None,
            cli_gram_arg: None,
            active_gram_sig: None,
            current_theme: Theme::fluent_dark(),
            pending_toast: None,
            last_caret: CaretRect {
                x: 100,
                y: 200,
                width: 2,
                height: 20,
            },
            commits_since_save: 0,
            ui_tx: UiSender::new(tx),
        };

        // Notepad window 1 -> Chinese mode
        assert_eq!(
            st.handle_request(DaemonRequest::FocusChange {
                app_id: "notepad.exe".to_string(),
                window_id: 1,
            }),
            DaemonResponse::Ack
        );
        // TestKey 'n' -> eat = true
        assert_eq!(
            st.handle_request(DaemonRequest::TestKey {
                vkey: 0x4E,
                ch: Some('n'),
                mods: 0,
                pressed: true,
            }),
            DaemonResponse::TestResult { eat: true }
        );
        // Type 'n', 'h' -> composing "你好"
        let r1 = st.handle_request(DaemonRequest::KeyEvent {
            vkey: 0x4E,
            ch: Some('n'),
            mods: 0,
            pressed: true,
            caret: CaretRect { x: 100, y: 200, width: 2, height: 20 },
        });
        assert!(matches!(r1, DaemonResponse::KeyResult { handled: true, .. }));
        let _ = st.handle_request(DaemonRequest::KeyEvent {
            vkey: 0x48,
            ch: Some('h'),
            mods: 0,
            pressed: true,
            caret: CaretRect { x: 100, y: 200, width: 2, height: 20 },
        });
        // Space commits "你好"
        let r_commit = st.handle_request(DaemonRequest::KeyEvent {
            vkey: 0x20,
            ch: Some(' '),
            mods: 0,
            pressed: true,
            caret: CaretRect { x: 100, y: 200, width: 2, height: 20 },
        });
        assert_eq!(
            r_commit,
            DaemonResponse::KeyResult {
                handled: true,
                preedit: String::new(),
                commit_text: Some("你好".to_string()),
            }
        );

        // Drain UI commands to verify popup updates were emitted
        let mut saw_update = false;
        while let Ok(cmd) = rx.try_recv() {
            if matches!(cmd, UiCommand::Update(_)) {
                saw_update = true;
            }
        }
        assert!(saw_update);

        // Verify GetTheme & ToggleLanguage -> pending toast via GetPopup (macOS flow)
        assert!(matches!(
            st.handle_request(DaemonRequest::GetTheme),
            DaemonResponse::Theme(t) if t.id == "fluent_dark"
        ));
        assert_eq!(
            st.handle_request(DaemonRequest::ToggleLanguage),
            DaemonResponse::Ack
        );
        match st.handle_request(DaemonRequest::GetPopup) {
            DaemonResponse::Popup(p) => {
                assert!(p.visible);
                assert!(p.candidates.is_empty());
                assert_eq!(p.language_badge, "英");
            }
            other => panic!("expected mode toast popup, got {other:?}"),
        }
        // Second GetPopup after consuming toast should be hidden
        match st.handle_request(DaemonRequest::GetPopup) {
            DaemonResponse::Popup(p) => assert!(!p.visible),
            other => panic!("expected hidden popup, got {other:?}"),
        }

        // Verify combined KeyEventWithPopup (single round-trip for macOS IMKit)
        let _ = st.handle_request(DaemonRequest::ToggleLanguage); // back to Chinese
        match st.handle_request(DaemonRequest::KeyEventWithPopup {
            vkey: 0x4E,
            ch: Some('n'),
            mods: 0,
            pressed: true,
            caret: CaretRect::default(),
        }) {
            DaemonResponse::KeyWithPopup {
                handled,
                preedit,
                commit_text,
                popup,
            } => {
                assert!(handled);
                assert_eq!(preedit, "n");
                assert!(commit_text.is_none());
                assert!(popup.visible);
                assert!(!popup.candidates.is_empty());
            }
            other => panic!("expected KeyWithPopup, got {other:?}"),
        }
        // Space commits and immediately returns hidden popup in the same response
        match st.handle_request(DaemonRequest::KeyEventWithPopup {
            vkey: 0x20,
            ch: Some(' '),
            mods: 0,
            pressed: true,
            caret: CaretRect::default(),
        }) {
            DaemonResponse::KeyWithPopup {
                handled,
                preedit,
                commit_text,
                popup,
            } => {
                assert!(handled);
                assert!(preedit.is_empty());
                assert!(commit_text.is_some());
                assert!(!popup.visible);
            }
            other => panic!("expected KeyWithPopup commit, got {other:?}"),
        }

        // Verify apostrophe via pure text channel (vkey = vkey::UNKNOWN = 0, ch = '\'') acts as syllable
        // separator (xi'an / yu'e) and NEVER triggers vkey::RIGHT (0x27) cursor movement
        for (vk, ch) in [(0x58u16, 'x'), (0x49u16, 'i'), (vkey::UNKNOWN, '\''), (0x41u16, 'a'), (0x4Eu16, 'n')] {
            let _ = st.handle_request(DaemonRequest::KeyEventWithPopup {
                vkey: vk,
                ch: Some(ch),
                mods: 0,
                pressed: true,
                caret: CaretRect::default(),
            });
        }
        match st.handle_request(DaemonRequest::GetPopup) {
            DaemonResponse::Popup(p) => {
                assert!(p.visible);
                assert_eq!(p.highlighted, 0, "apostrophe must not advance candidate highlight");
                assert!(p.preedit.contains('\''), "expected xi'an split preedit, got {}", p.preedit);
            }
            other => panic!("expected popup for xi'an, got {other:?}"),
        }

        // Verify punctuation & Shift+digit symbols strictly stay on the text channel (never collide with VK_*)
        assert_eq!(
            translate_vkey(vkey::UNKNOWN, Some('\''), 0, true).map(|e| e.code),
            Some(KeyCode::Char('\''))
        );
        assert_eq!(
            translate_vkey(vkey::UNKNOWN, Some('"'), MOD_SHIFT, true).map(|e| e.code),
            Some(KeyCode::Char('"'))
        );
        for (vk, sym) in [(0x31u16, '!'), (0x35u16, '%'), (0x37u16, '&'), (0x39u16, '(')] {
            assert_eq!(
                translate_vkey(vk, Some(sym), MOD_SHIFT, true).map(|e| e.code),
                Some(KeyCode::Char(sym))
            );
        }
        // Home / End and macOS function-key PUA / C1 control scalars must pass through (None), never become text
        assert_eq!(translate_vkey(vkey::HOME, Some('\u{F729}'), 0, true), None);
        assert_eq!(translate_vkey(vkey::END, Some('\u{F72B}'), 0, true), None);
        assert_eq!(translate_vkey(vkey::UNKNOWN, Some('\u{F704}'), 0, true), None);
        assert_eq!(translate_vkey(vkey::UNKNOWN, Some('\u{0085}'), 0, true), None);
    }
}
