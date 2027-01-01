use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use azpinyin_lm::{GramModel, Lexicon, UserDict};

use crate::decoder::{decode_cached, Candidate, DecodeCache, DecoderConfig};
use crate::keymap::{Action, KeyCode, KeyEvent, Keymap};
use crate::opencc::{contains_traditional_only_char, convert_to_traditional, TraditionalStyle};
use crate::reranker::{NoopReranker, Reranker};
use crate::state::{to_full_width_char, to_full_width_str, InputState, LanguageMode, StateManager};
use crate::vmode::{DateTimeInfo, VMode};

#[derive(Debug, Clone)]
pub struct UiSnapshot {
    pub is_composing: bool,
    pub preedit: String,
    pub raw_input: String,
    pub page: usize,
    pub page_size: usize,
    pub highlighted_in_page: usize,
    pub total_candidates: usize,
    pub page_candidates: Vec<Candidate>,
    pub state: InputState,
    /// True in numeric/math/date V-mode (e.g. `v2223442`) where digits stay input and `a`..`i` select candidates.
    pub vmode_alpha_select: bool,
}

#[derive(Debug, Clone)]
pub struct EngineOutput {
    pub handled: bool,
    pub commit_text: Option<String>,
    pub snapshot: UiSnapshot,
}

pub struct Engine {
    pub lexicon: Lexicon,
    pub gram: Option<GramModel>,
    pub user_dict: UserDict,
    pub decoder_cfg: DecoderConfig,
    pub vmode: VMode,
    pub state_mgr: StateManager,
    pub keymap: Keymap,
    pub page_size: usize,
    pub enable_self_learning: bool,
    pub enable_vmode: bool,
    pub enable_emoji_suggestions: bool,
    pub auto_halfwidth_punct_after_digit: bool,
    pub secure_mode: bool,
    pub traditional_style: TraditionalStyle,
    /// Direct custom phrases active in normal pinyin mode (e.g. `myemail` -> `user@example.com`).
    pub custom_phrases: HashMap<String, String>,
    pub now_override: Option<DateTimeInfo>,

    // Active composition buffer
    raw_input: String,
    /// Prefix text already selected during incremental partial selection.
    locked_prefix_text: String,
    locked_prefix_pinyin: Vec<String>,
    candidates: Vec<Candidate>,
    preedit: String,
    page: usize,
    highlighted_in_page: usize,
    last_committed_word: Option<String>,
    /// True when the immediately preceding idle character was an ASCII digit (`0..=9`),
    /// enabling automatic half-width punctuation for `3.14`, `12:30`, `192.168.1.1`, `1/2`.
    last_idle_was_digit: bool,
    /// True surrounding text read from the host app before the caret (via TSF/IMKit).
    external_context: Option<String>,
    /// Most recent learned commit `(text, pinyin, prev_ctx)` eligible for instant Backspace undo.
    last_learned_commit: Option<(String, String, Option<String>)>,
    decode_cache: DecodeCache,
    reranker: Box<dyn Reranker>,
}

impl Engine {
    pub fn new(lexicon: Lexicon, user_dict: UserDict) -> Self {
        Self::with_gram(lexicon, None, user_dict)
    }

    pub fn with_gram(lexicon: Lexicon, gram: Option<GramModel>, user_dict: UserDict) -> Self {
        Self {
            lexicon,
            gram,
            user_dict,
            decoder_cfg: DecoderConfig::default(),
            vmode: VMode::default(),
            state_mgr: StateManager::default(),
            keymap: Keymap::default(),
            page_size: 5,
            enable_self_learning: true,
            enable_vmode: true,
            enable_emoji_suggestions: true,
            auto_halfwidth_punct_after_digit: true,
            secure_mode: false,
            traditional_style: TraditionalStyle::Standard,
            custom_phrases: HashMap::new(),
            now_override: None,
            raw_input: String::new(),
            locked_prefix_text: String::new(),
            locked_prefix_pinyin: Vec::new(),
            candidates: Vec::new(),
            preedit: String::new(),
            page: 0,
            highlighted_in_page: 0,
            last_committed_word: None,
            last_idle_was_digit: false,
            external_context: None,
            last_learned_commit: None,
            decode_cache: DecodeCache::default(),
            reranker: Box::new(NoopReranker),
        }
    }

    /// Install a custom second-stage reranker (e.g., optional local ONNX/Candle model).
    pub fn set_reranker(&mut self, reranker: Box<dyn Reranker>) {
        self.reranker = reranker;
        self.decode_cache.clear();
    }

    /// Hot-swap the zero-copy mmap `.gram` language model and invalidate decode cache.
    pub fn set_gram(&mut self, gram: Option<GramModel>) {
        self.gram = gram;
        self.decode_cache.clear();
    }

    /// Supply real text preceding the caret (from TSF `GetSelection`/`ShiftStart` or IMKit).
    pub fn set_external_context(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.external_context = None;
        } else {
            let chars: Vec<char> = trimmed.chars().collect();
            let start = chars.len().saturating_sub(12);
            self.external_context = Some(chars[start..].iter().collect());
        }
    }

    /// Enable or disable secure/password-field privacy protection (disables self-learning & emoji).
    pub fn set_secure_mode(&mut self, secure: bool) {
        self.secure_mode = secure;
        if secure {
            self.last_learned_commit = None;
        }
    }

    /// Track whether the user just passed through an idle ASCII digit (`0..=9`) so `.` `:` `,` `/`
    /// immediately following a digit automatically stay half-width (`3.14`, `12:30`, `192.168.1.1`).
    pub fn note_idle_passthrough_key(&mut self, ch: Option<char>) {
        if self.is_composing() {
            return;
        }
        self.last_idle_was_digit = ch.is_some_and(|c| c.is_ascii_digit());
    }

    fn should_keep_halfwidth_punct_after_digit(&self, c: char) -> bool {
        if !self.auto_halfwidth_punct_after_digit || !matches!(c, '.' | ':' | ',' | '/') {
            return false;
        }
        if self.last_idle_was_digit {
            return true;
        }
        self.external_context
            .as_deref()
            .and_then(|s| s.chars().last())
            .is_some_and(|ch| ch.is_ascii_digit())
    }

    /// Called when user presses Backspace immediately after committing a word (while idle).
    /// Reverts the just-recorded UserDict frequency/bigram boost so accidental mis-selections never pollute learning.
    pub fn on_idle_backspace(&mut self) -> bool {
        if let Some((text, py, prev)) = self.last_learned_commit.take() {
            self.user_dict.undo_commit(&text, &py, prev.as_deref());
            self.decode_cache.clear();
            return true;
        }
        false
    }

    pub fn is_composing(&self) -> bool {
        !self.raw_input.is_empty() || !self.locked_prefix_text.is_empty()
    }

    /// Read-only check for TSF `OnTestKeyDown`: returns `true` if `process_key` would consume this event,
    /// without mutating any engine or keymap state.
    pub fn would_handle_key(&self, event: KeyEvent) -> bool {
        if !event.pressed {
            return false;
        }
        let norm_code = if event.modifiers.ctrl || event.modifiers.alt || event.modifiers.meta {
            match event.code {
                KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
                other => other,
            }
        } else {
            event.code
        };
        let chord = crate::keymap::KeyChord::new(event.modifiers, norm_code);
        if self.keymap.global_bindings.contains_key(&chord) {
            return true;
        }
        if self.is_composing() && self.keymap.composing_bindings.contains_key(&chord) {
            return true;
        }
        if event.modifiers.ctrl || event.modifiers.alt || event.modifiers.meta {
            return false;
        }
        let st = self.state_mgr.current();
        if st.full_width && !self.is_composing() {
            if event.code == KeyCode::Space {
                return true;
            }
            let fw_ch = match event.code {
                KeyCode::Char(c) => Some(c),
                KeyCode::Period => Some('.'),
                KeyCode::Comma => Some(','),
                KeyCode::Minus => Some('-'),
                KeyCode::Equal => Some('='),
                KeyCode::LeftBracket => Some('['),
                KeyCode::RightBracket => Some(']'),
                _ => None,
            };
            if fw_ch.and_then(to_full_width_char).is_some() {
                return true;
            }
        }
        if st.language == LanguageMode::English {
            return false;
        }
        let ch = match event.code {
            KeyCode::Char(c) => Some(c),
            KeyCode::Period => Some('.'),
            KeyCode::Comma => Some(','),
            KeyCode::Minus => Some('-'),
            KeyCode::Equal => Some('='),
            KeyCode::LeftBracket => Some('['),
            KeyCode::RightBracket => Some(']'),
            _ => None,
        };
        let Some(c) = ch else {
            return false;
        };
        if self.in_vmode()
            && (c.is_ascii_alphanumeric()
                || matches!(c, '+' | '-' | '*' | '/' | '^' | '(' | ')' | '.'))
        {
            return true;
        }
        if c.is_ascii_lowercase()
            || (c == '\'' && !self.raw_input.is_empty())
            || (c.is_ascii_uppercase() && self.is_composing())
        {
            return true;
        }
        if self.is_composing() {
            return true;
        }
        if self.should_keep_halfwidth_punct_after_digit(c) {
            return false;
        }
        st.punctuation == crate::state::PunctuationMode::Chinese
            && matches!(
                c,
                ',' | '.' | '?' | '!' | ':' | ';' | '(' | ')' | '[' | ']' | '<' | '>' | '\\' | '^' | '_' | '$' | '"' | '\''
            )
    }

    pub fn on_focus_change(&mut self, app_id: &str, window_id: u64) -> UiSnapshot {
        self.clear_composition();
        self.external_context = None;
        self.last_learned_commit = None;
        self.last_idle_was_digit = false;
        self.secure_mode = false;
        self.decode_cache.clear();
        self.state_mgr.on_focus_change(app_id, window_id);
        self.snapshot()
    }

    pub fn clear_composition(&mut self) {
        self.raw_input.clear();
        self.locked_prefix_text.clear();
        self.locked_prefix_pinyin.clear();
        self.candidates.clear();
        self.preedit.clear();
        self.page = 0;
        self.highlighted_in_page = 0;
        self.decode_cache.clear();
    }

    pub fn snapshot(&self) -> UiSnapshot {
        let st = self.state_mgr.current();
        let start = self.page * self.page_size;
        let end = (start + self.page_size).min(self.candidates.len());
        let mut page_candidates = if start < self.candidates.len() {
            self.candidates[start..end].to_vec()
        } else {
            Vec::new()
        };
        if st.traditional {
            for c in &mut page_candidates {
                c.text = convert_to_traditional(&c.text, self.traditional_style);
            }
        }
        let mut full_preedit = if st.traditional && !self.locked_prefix_text.is_empty() {
            convert_to_traditional(&self.locked_prefix_text, self.traditional_style)
        } else {
            self.locked_prefix_text.clone()
        };
        if !self.preedit.is_empty() {
            if !full_preedit.is_empty() {
                full_preedit.push(' ');
            }
            full_preedit.push_str(&self.preedit);
        }

        UiSnapshot {
            is_composing: self.is_composing(),
            preedit: full_preedit,
            raw_input: self.raw_input.clone(),
            page: self.page,
            page_size: self.page_size,
            highlighted_in_page: self.highlighted_in_page,
            total_candidates: self.candidates.len(),
            page_candidates,
            state: st,
            vmode_alpha_select: self.vmode_uses_alpha_select(),
        }
    }

    fn format_commit_text(&self, text: String) -> String {
        let st = self.state_mgr.current();
        let mut out = if st.traditional {
            convert_to_traditional(&text, self.traditional_style)
        } else {
            text
        };
        if st.full_width {
            out = to_full_width_str(&out);
        }
        out
    }

    /// Returns true when V-mode is editing a numeric/math/date expression (e.g. `v1234`, `v(1+2)*3`)
    /// so digits `0..9` stay as expression input and lowercase letters `a`..`i` select candidates directly
    /// (Microsoft Pinyin convention; `n`/`y`/`r` date suffixes do not collide with `a`..`i`).
    pub fn vmode_uses_alpha_select(&self) -> bool {
        self.in_vmode()
            && self.raw_input.len() >= 2
            && !self.candidates.is_empty()
            && self.raw_input.get(1..).is_some_and(|rest| {
                rest.bytes().any(|b| {
                    b.is_ascii_digit()
                        || matches!(b, b'+' | b'-' | b'*' | b'/' | b'^' | b'(' | b')' | b'.')
                })
            })
    }

    /// Process a key event from the platform shell (TSF / IMKit / CLI).
    pub fn process_key(&mut self, event: KeyEvent) -> EngineOutput {
        // 1. Check keymap bindings first (global + composing + tap-Shift)
        if let Some(action) = self.keymap.resolve(event, self.is_composing()) {
            // In V-mode, operators/minus/equal/dot are always expression characters.
            // Digits stay as expression input when right after 'v' or while typing a numeric/math/date expression;
            // for pure-letter V-mode shortcuts (e.g. `vrq`, `vfh`), digits 1..=9 select candidates directly.
            let vmode_owns_char = self.in_vmode()
                && matches!(
                    event.code,
                    KeyCode::Minus | KeyCode::Equal | KeyCode::Period | KeyCode::Comma
                )
                && event.modifiers.is_empty();
            let vmode_body_is_expr = self.in_vmode()
                && (self.raw_input.len() == 1
                    || self.raw_input.get(1..).is_some_and(|rest| {
                        rest.bytes().any(|b| {
                            b.is_ascii_digit()
                                || matches!(
                                    b,
                                    b'+' | b'-' | b'*' | b'/' | b'^' | b'(' | b')' | b'.'
                                )
                        })
                    }));
            let vmode_digit_input = self.in_vmode()
                && matches!(event.code, KeyCode::Char(c) if c.is_ascii_digit())
                && event.modifiers.is_empty()
                && vmode_body_is_expr;

            if !vmode_owns_char && !vmode_digit_input {
                return self.handle_action(action);
            }
        }

        if !event.pressed {
            return EngineOutput {
                handled: false,
                commit_text: None,
                snapshot: self.snapshot(),
            };
        }

        // Ignore shortcuts with Ctrl/Alt/Meta when not bound above
        if event.modifiers.ctrl || event.modifiers.alt || event.modifiers.meta {
            return EngineOutput {
                handled: false,
                commit_text: None,
                snapshot: self.snapshot(),
            };
        }

        // In English mode, pass normal characters through (or convert to full-width when full_width is enabled)
        let cur_state = self.state_mgr.current();
        if cur_state.language == LanguageMode::English {
            if cur_state.full_width {
                let raw_c = match event.code {
                    KeyCode::Space => Some(' '),
                    KeyCode::Char(c) => Some(c),
                    KeyCode::Period => Some('.'),
                    KeyCode::Comma => Some(','),
                    KeyCode::Minus => Some('-'),
                    KeyCode::Equal => Some('='),
                    KeyCode::LeftBracket => Some('['),
                    KeyCode::RightBracket => Some(']'),
                    _ => None,
                };
                if let Some(fw) = raw_c.and_then(to_full_width_char) {
                    return EngineOutput {
                        handled: true,
                        commit_text: Some(fw.to_string()),
                        snapshot: self.snapshot(),
                    };
                }
            }
            return EngineOutput {
                handled: false,
                commit_text: None,
                snapshot: self.snapshot(),
            };
        }

        // Idle Space in Chinese + Full-width mode outputs ideographic full-width space (U+3000)
        if !self.is_composing() && cur_state.full_width && event.code == KeyCode::Space {
            return EngineOutput {
                handled: true,
                commit_text: Some("\u{3000}".to_string()),
                snapshot: self.snapshot(),
            };
        }

        // 2. Chinese mode character input
        let ch = match event.code {
            KeyCode::Char(c) => Some(c),
            KeyCode::Period => Some('.'),
            KeyCode::Comma => Some(','),
            KeyCode::Minus => Some('-'),
            KeyCode::Equal => Some('='),
            KeyCode::LeftBracket => Some('['),
            KeyCode::RightBracket => Some(']'),
            _ => None,
        };

        if let Some(c) = ch {
            // If currently in V-mode, allow letters, digits, arithmetic operators, dots, parens.
            // In numeric/math/date V-mode, `a`..`i` directly select the corresponding candidate on the current page
            // (matching Microsoft Pinyin; date suffixes `n`/`y`/`r` never collide with `a`..`i`).
            if self.in_vmode() {
                if self.vmode_uses_alpha_select() && matches!(c, 'a'..='i') {
                    let slot = (c as u8 - b'a') as usize;
                    let idx = self.page * self.page_size + slot;
                    if slot < self.page_size && idx < self.candidates.len() {
                        return self.handle_action(Action::SelectCandidate(slot));
                    }
                }
                if c.is_ascii_alphanumeric()
                    || matches!(c, '+' | '-' | '*' | '/' | '^' | '(' | ')' | '.')
                {
                    self.raw_input.push(c);
                    self.recompute();
                    return EngineOutput {
                        handled: true,
                        commit_text: None,
                        snapshot: self.snapshot(),
                    };
                }
            }

            // Standard pinyin input: lowercase ASCII letters or apostrophe separator while composing
            if c.is_ascii_lowercase() || (c == '\'' && !self.raw_input.is_empty()) {
                let mut auto_commit = None;
                if self.raw_input.len() >= 64 {
                    auto_commit = self
                        .commit_candidate_at(self.current_candidate_index())
                        .or_else(|| {
                            let raw = self.take_raw_commit();
                            if raw.is_empty() { None } else { Some(raw) }
                        });
                }
                self.raw_input.push(c);
                self.recompute();
                return EngineOutput {
                    handled: true,
                    commit_text: auto_commit,
                    snapshot: self.snapshot(),
                };
            }

            // Uppercase letter while composing: allow mixed-case English or pass through when idle
            if c.is_ascii_uppercase() && self.is_composing() {
                let mut auto_commit = None;
                if self.raw_input.len() >= 64 {
                    auto_commit = self
                        .commit_candidate_at(self.current_candidate_index())
                        .or_else(|| {
                            let raw = self.take_raw_commit();
                            if raw.is_empty() { None } else { Some(raw) }
                        });
                }
                self.raw_input.push(c);
                self.recompute();
                return EngineOutput {
                    handled: true,
                    commit_text: auto_commit,
                    snapshot: self.snapshot(),
                };
            }

            // Punctuation / non-pinyin ASCII handling
            if !self.is_composing() {
                if self.should_keep_halfwidth_punct_after_digit(c) {
                    self.last_idle_was_digit = false;
                    return EngineOutput {
                        handled: false,
                        commit_text: None,
                        snapshot: self.snapshot(),
                    };
                }
                self.last_idle_was_digit = c.is_ascii_digit();
                if let Some(mapped) = self.state_mgr.map_punctuation(c) {
                    return EngineOutput {
                        handled: true,
                        commit_text: Some(mapped),
                        snapshot: self.snapshot(),
                    };
                }
                if cur_state.full_width {
                    if let Some(fw) = to_full_width_char(c) {
                        return EngineOutput {
                            handled: true,
                            commit_text: Some(fw.to_string()),
                            snapshot: self.snapshot(),
                        };
                    }
                }
                return EngineOutput {
                    handled: false,
                    commit_text: None,
                    snapshot: self.snapshot(),
                };
            } else {
                // Typing punctuation while composing commits top candidate (or raw input fallback) + punctuation
                let mut committed = self
                    .commit_candidate_at(self.current_candidate_index())
                    .unwrap_or_else(|| self.take_raw_commit());
                if let Some(mapped) = self.state_mgr.map_punctuation(c) {
                    committed.push_str(&mapped);
                } else if cur_state.full_width {
                    committed.push(to_full_width_char(c).unwrap_or(c));
                } else {
                    committed.push(c);
                }
                return EngineOutput {
                    handled: true,
                    commit_text: Some(committed),
                    snapshot: self.snapshot(),
                };
            }
        }

        EngineOutput {
            handled: false,
            commit_text: None,
            snapshot: self.snapshot(),
        }
    }

    /// Convenience helper for typing a string of ASCII keys directly (great for tests & CLI).
    pub fn type_ascii(&mut self, s: &str) -> UiSnapshot {
        for ch in s.chars() {
            let code = match ch {
                '.' => KeyCode::Period,
                ',' => KeyCode::Comma,
                '-' => KeyCode::Minus,
                '=' => KeyCode::Equal,
                ' ' => KeyCode::Space,
                c => KeyCode::Char(c),
            };
            self.process_key(KeyEvent {
                code,
                modifiers: crate::keymap::Modifiers::NONE,
                pressed: true,
            });
        }
        self.snapshot()
    }

    fn in_vmode(&self) -> bool {
        self.enable_vmode && self.raw_input.starts_with('v')
    }

    fn current_candidate_index(&self) -> usize {
        self.page * self.page_size + self.highlighted_in_page
    }

    /// Execute a resolved high-level `Action` directly (used for chord-only triggers such as `Ctrl+Shift`).
    pub fn trigger_action(&mut self, action: Action) -> EngineOutput {
        self.handle_action(action)
    }

    fn handle_action(&mut self, action: Action) -> EngineOutput {
        let mut commit_text = None;
        match action {
            Action::ToggleLanguage => {
                // If composing when switching to English, commit raw ASCII buffer cleanly
                if self.is_composing() {
                    let raw = self.take_raw_commit();
                    if !raw.is_empty() {
                        commit_text = Some(raw);
                    }
                }
                self.state_mgr.toggle_language();
            }
            Action::TogglePunctuation => {
                self.state_mgr.toggle_punctuation();
            }
            Action::ToggleFullWidth => {
                self.state_mgr.toggle_full_width();
            }
            Action::ToggleTraditional => {
                self.state_mgr.toggle_traditional();
                if self.is_composing() {
                    self.recompute();
                }
            }
            Action::CommitSelected => {
                if self.candidates.is_empty() {
                    if self.is_composing() {
                        let raw = self.take_raw_commit();
                        if !raw.is_empty() {
                            commit_text = Some(raw);
                        }
                    }
                } else {
                    commit_text = self.commit_candidate_at(self.current_candidate_index());
                }
            }
            Action::SelectFirstChar => {
                commit_text = self.commit_word_edge_char(true);
            }
            Action::SelectLastChar => {
                commit_text = self.commit_word_edge_char(false);
            }
            Action::CommitRaw => {
                let raw = self.take_raw_commit();
                if !raw.is_empty() {
                    commit_text = Some(raw);
                }
            }
            Action::SelectCandidate(slot) => {
                let idx = self.page * self.page_size + slot;
                if idx < self.candidates.len() {
                    commit_text = self.commit_candidate_at(idx);
                }
            }
            Action::PageNext => {
                let next_start = (self.page + 1) * self.page_size;
                if next_start < self.candidates.len() {
                    self.page += 1;
                    self.highlighted_in_page = 0;
                }
            }
            Action::PagePrev => {
                if self.page > 0 {
                    self.page -= 1;
                    self.highlighted_in_page = 0;
                }
            }
            Action::CursorNext => {
                let cur_page_len = self
                    .candidates
                    .len()
                    .saturating_sub(self.page * self.page_size)
                    .min(self.page_size);
                if self.highlighted_in_page + 1 < cur_page_len {
                    self.highlighted_in_page += 1;
                } else if (self.page + 1) * self.page_size < self.candidates.len() {
                    self.page += 1;
                    self.highlighted_in_page = 0;
                }
            }
            Action::CursorPrev => {
                if self.highlighted_in_page > 0 {
                    self.highlighted_in_page -= 1;
                } else if self.page > 0 {
                    self.page -= 1;
                    self.highlighted_in_page = self.page_size.saturating_sub(1);
                }
            }
            Action::DeleteUserCandidate => {
                let idx = self.current_candidate_index();
                if let Some(cand) = self.candidates.get(idx).cloned() {
                    if !cand.pinyin.is_empty() {
                        self.user_dict.delete_phrase(&cand.pinyin, &cand.text);
                        self.recompute();
                    }
                }
            }
            Action::Backspace => {
                if !self.raw_input.is_empty() {
                    self.raw_input.pop();
                    self.recompute();
                } else if !self.locked_prefix_text.is_empty() {
                    self.locked_prefix_text.clear();
                    self.locked_prefix_pinyin.clear();
                    self.recompute();
                }
            }
            Action::Clear => {
                self.clear_composition();
            }
        }

        EngineOutput {
            handled: true,
            commit_text,
            snapshot: self.snapshot(),
        }
    }

    fn take_raw_commit(&mut self) -> String {
        let mut out = std::mem::take(&mut self.locked_prefix_text);
        let cleaned_raw = strip_pinyin_separators(&self.raw_input);
        out.push_str(&cleaned_raw);
        self.clear_composition();
        out
    }

    fn commit_candidate_at(&mut self, idx: usize) -> Option<String> {
        let cand = self.candidates.get(idx)?.clone();
        let now = now_unix_secs();

        // Append candidate to locked prefix
        if !self.locked_prefix_text.is_empty()
            && self.decoder_cfg.auto_space_cn_en
            && needs_cn_en_space(&self.locked_prefix_text, &cand.text)
        {
            self.locked_prefix_text.push(' ');
        }
        self.locked_prefix_text.push_str(&cand.text);
        if !cand.pinyin.is_empty() {
            self.locked_prefix_pinyin.push(cand.pinyin.clone());
        }

        // Advance raw_input past consumed bytes
        if cand.consumed_bytes >= self.raw_input.len() {
            let full_text = std::mem::take(&mut self.locked_prefix_text);
            let full_py = self.locked_prefix_pinyin.join("'");
            let prev_ctx = self
                .external_context
                .as_deref()
                .or(self.last_committed_word.as_deref())
                .map(str::to_string);
            // Learn committed phrase/sentence + contextual bigram into UserDict (never in password/secure fields)
            if self.enable_self_learning && !self.secure_mode && !full_py.is_empty() {
                self.user_dict.record_commit(
                    &full_text,
                    &full_py,
                    prev_ctx.as_deref(),
                    now,
                );
                self.last_learned_commit = Some((full_text.clone(), full_py, prev_ctx));
            } else {
                self.last_learned_commit = None;
            }
            self.last_committed_word = Some(full_text.clone());
            self.last_idle_was_digit = full_text
                .chars()
                .last()
                .is_some_and(|ch| ch.is_ascii_digit());
            self.external_context = None;
            self.clear_composition();
            Some(self.format_commit_text(full_text))
        } else {
            // Partial selection: record chosen piece and keep decoding remainder
            if self.enable_self_learning && !self.secure_mode && !cand.pinyin.is_empty() {
                self.user_dict.record_commit(
                    &cand.text,
                    &cand.pinyin,
                    self.last_committed_word.as_deref(),
                    now,
                );
            }
            self.last_committed_word = Some(cand.text.clone());
            let rest = self.raw_input[cand.consumed_bytes..].trim_start_matches('\'').to_string();
            self.raw_input = rest;
            self.recompute();
            None
        }
    }

    /// 以词定字：从当前高亮词中只上屏首字或尾字
    fn commit_word_edge_char(&mut self, first: bool) -> Option<String> {
        let idx = self.current_candidate_index();
        let cand = self.candidates.get(idx)?.clone();
        let st = self.state_mgr.current();
        let effective = if st.traditional {
            convert_to_traditional(&cand.text, self.traditional_style)
        } else {
            cand.text
        };
        let chosen = if first {
            effective.chars().next()?
        } else {
            effective.chars().last()?
        };
        let prefix = std::mem::take(&mut self.locked_prefix_text);
        let mut out = if st.traditional && !prefix.is_empty() {
            convert_to_traditional(&prefix, self.traditional_style)
        } else {
            prefix
        };
        out.push(chosen);
        self.clear_composition();
        Some(if st.full_width {
            to_full_width_str(&out)
        } else {
            out
        })
    }

    fn recompute(&mut self) {
        self.page = 0;
        self.highlighted_in_page = 0;

        if self.raw_input.is_empty() {
            self.candidates.clear();
            self.preedit.clear();
            return;
        }

        if self.enable_vmode && VMode::is_trigger(&self.raw_input) {
            self.preedit = self.raw_input.clone();
            self.candidates = self.vmode.evaluate(&self.raw_input, self.now_override);
            return;
        }

        let ctx_before = self
            .external_context
            .as_deref()
            .or(self.last_committed_word.as_deref());
        let res = decode_cached(
            &self.raw_input,
            &self.lexicon,
            self.gram.as_ref(),
            &self.user_dict,
            &self.decoder_cfg,
            ctx_before,
            now_unix_secs(),
            &mut self.decode_cache,
        );
        self.preedit = res.preedit;
        let mut cands = res.candidates;

        // In Simplified Chinese mode, keep candidates strictly Simplified by filtering out
        // Traditional-only variants from `zi.dict.yaml` / mixed tables (e.g. `詞`, `於`, `與`,
        // `語`, `預`, `餘`, `後`, `帶`, `這`, `髮`, `複`, `鐘`, `製`), while preserving a safety
        // fallback if an ultra-rare reading has no Simplified candidate at all.
        // Traditional candidates appear only after explicitly switching to Traditional mode.
        if !self.state_mgr.current().traditional {
            let has_non_trad = cands
                .iter()
                .any(|c| c.is_english || !contains_traditional_only_char(&c.text));
            if has_non_trad {
                cands.retain(|c| c.is_english || !contains_traditional_only_char(&c.text));
            }
        }

        // Lightweight Qingjian-style `rq` / `sj` / `xq` quick date/time suggestions (placed cleanly after top Chinese word)
        let lower_raw = self.raw_input.to_ascii_lowercase();
        if self.enable_vmode && matches!(lower_raw.as_str(), "rq" | "sj" | "xq") {
            let v_items = self
                .vmode
                .evaluate(&format!("v{lower_raw}"), self.now_override);
            let insert_at = cands.len().min(1);
            for (offset, mut item) in v_items.into_iter().take(2).enumerate() {
                item.consumed_bytes = self.raw_input.len();
                if !cands.iter().any(|c| c.text == item.text) {
                    cands.insert((insert_at + offset).min(cands.len()), item);
                }
            }
        }

        // Non-intrusive companion Emoji & technical symbols (slots 4-5 only; never displaces Top-3 Chinese words)
        if self.enable_emoji_suggestions && !self.secure_mode && self.locked_prefix_text.is_empty() {
            let extras = crate::emoji::lookup_companion(&lower_raw);
            if !extras.is_empty() {
                let base_slot = cands.len().min(3);
                for (offset, &(glyph, tag)) in extras.iter().enumerate() {
                    if !cands.iter().any(|c| c.text == glyph) {
                        cands.insert(
                            (base_slot + offset).min(cands.len()),
                            Candidate {
                                text: glyph.to_string(),
                                pinyin: String::new(),
                                consumed_bytes: self.raw_input.len(),
                                score: -12.0 - offset as f32,
                                is_full_match: true,
                                is_english: false,
                                comment: Some(tag.to_string()),
                            },
                        );
                    }
                }
            }
        }

        // Inject exact user custom phrase at top if matched
        if let Some(phrase) = self.custom_phrases.get(&lower_raw) {
            cands.retain(|c| c.text != *phrase);
            cands.insert(
                0,
                Candidate {
                    text: phrase.clone(),
                    pinyin: String::new(),
                    consumed_bytes: self.raw_input.len(),
                    score: 1000.0,
                    is_full_match: true,
                    is_english: false,
                    comment: Some("自定义短语".to_string()),
                },
            );
        }

        // Optional pluggable second-stage reranker (NoopReranker by default = 0 overhead)
        self.reranker
            .rerank(ctx_before.unwrap_or_default(), &self.raw_input, &mut cands);
        self.candidates = cands;
    }
}

/// Strip pinyin syllable separators (`'`) when committing raw ASCII via Enter (`CommitRaw`),
/// while preserving genuine English contractions (`don't`, `it's`, `I'm`, `we're`, `you've`, `I'll`, `I'd`).
fn strip_pinyin_separators(raw: &str) -> String {
    if !raw.contains('\'') {
        return raw.to_string();
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = raw[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if ch == '\'' {
            let prev_alpha = i > 0 && bytes[i - 1].is_ascii_alphabetic();
            let rest = &raw[i + 1..];
            let suffix_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphabetic())
                .count();
            let suffix = rest[..suffix_len].to_ascii_lowercase();
            let is_en_contraction = prev_alpha
                && matches!(
                    suffix.as_str(),
                    "t" | "s" | "m" | "d" | "re" | "ve" | "ll"
                );
            if is_en_contraction {
                out.push('\'');
            }
        } else {
            out.push(ch);
        }
        i += ch_len;
    }
    out
}

fn needs_cn_en_space(left: &str, right: &str) -> bool {
    let Some(lc) = left.chars().last() else {
        return false;
    };
    let Some(rc) = right.chars().next() else {
        return false;
    };
    let l_en = lc.is_ascii_alphanumeric();
    let r_en = rc.is_ascii_alphanumeric();
    l_en != r_en && !lc.is_whitespace() && !rc.is_whitespace()
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::Modifiers;
    use azpinyin_lm::seed::build_seed_lexicon;

    #[test]
    fn end_to_end_typing_selection_learning_and_deletion() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 1);

        // Type full sentence and commit with Space
        let snap = engine.type_ascii("yongrustxieyigeshurufa");
        assert_eq!(snap.page_candidates[0].text, "用 Rust 写一个输入法");

        let out = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(out.commit_text.as_deref(), Some("用 Rust 写一个输入法"));
        assert!(!out.snapshot.is_composing);
    }

    #[test]
    fn user_learning_and_ctrl_delete_work() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 1);

        // Teach custom phrase "阿兹拼音" for "a'zi'pin'yin"
        engine
            .user_dict
            .record_commit("阿兹拼音", "a'zi'pin'yin", None, now_unix_secs());

        let snap = engine.type_ascii("azipinyin");
        assert_eq!(snap.page_candidates[0].text, "阿兹拼音");

        // Delete with Ctrl+Delete -> disappears immediately
        let out = engine.process_key(KeyEvent {
            code: KeyCode::Delete,
            modifiers: Modifiers::CTRL,
            pressed: true,
        });
        assert!(out.snapshot.page_candidates.iter().all(|c| c.text != "阿兹拼音"));
    }

    #[test]
    fn vmode_integration_in_engine() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 1);

        let snap = engine.type_ascii("v1234.5");
        assert_eq!(snap.page_candidates[0].text, "一千二百三十四点五");
        assert_eq!(snap.page_candidates[1].text, "壹仟贰佰叁拾肆元伍角");

        let out = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(out.commit_text.as_deref(), Some("一千二百三十四点五"));
    }

    #[test]
    fn word_to_char_selection_first_and_last() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 1);
        engine.keymap.bind_composing("-", Action::SelectFirstChar);
        engine.keymap.bind_composing("=", Action::SelectLastChar);

        engine.type_ascii("shurufa");
        let first = engine.process_key(KeyEvent {
            code: KeyCode::Minus,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(first.commit_text.as_deref(), Some("输"));

        engine.type_ascii("shurufa");
        let last = engine.process_key(KeyEvent {
            code: KeyCode::Equal,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(last.commit_text.as_deref(), Some("法"));
    }

    #[test]
    fn global_shortcuts_when_idle_never_panic() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("code.exe", 42);
        assert_eq!(engine.state_mgr.current().language, LanguageMode::English);

        // Press Ctrl+Space while raw_input is empty -> switch to Chinese without panicking
        let out = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::CTRL,
            pressed: true,
        });
        assert!(out.handled);
        assert_eq!(out.snapshot.state.language, LanguageMode::Chinese);

        // Press Ctrl+. while raw_input is empty -> toggle punctuation
        let out_p = engine.process_key(KeyEvent {
            code: KeyCode::Period,
            modifiers: Modifiers::CTRL,
            pressed: true,
        });
        assert!(out_p.handled);
        assert_eq!(
            out_p.snapshot.state.punctuation,
            crate::state::PunctuationMode::Chinese
        );
    }

    #[test]
    fn single_initial_prefix_produces_candidates() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 9);

        let snap_d = engine.type_ascii("d");
        assert!(
            !snap_d.page_candidates.is_empty(),
            "single initial 'd' must produce single-character candidates"
        );
        assert!(snap_d.page_candidates.iter().any(|c| c.text == "的"));

        engine.clear_composition();
        let snap_zh = engine.type_ascii("zh");
        assert!(
            !snap_zh.page_candidates.is_empty(),
            "retroflex initial 'zh' must produce candidates"
        );
    }

    #[test]
    fn gibberish_long_input_commits_on_space_enter_and_punctuation() {
        let gibberish = "ljajlasdlfjalsdjfljalsjdfljasldfjlkajskf";
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 11);

        // 1. Space commits raw fallback and closes composition
        let snap = engine.type_ascii(gibberish);
        assert_eq!(snap.page_candidates.len(), 1);
        assert_eq!(snap.page_candidates[0].text, gibberish);
        let out_space = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(out_space.commit_text.as_deref(), Some(gibberish));
        assert!(!out_space.snapshot.is_composing);

        // 2. Enter commits raw text and closes composition
        engine.type_ascii(gibberish);
        let out_enter = engine.process_key(KeyEvent {
            code: KeyCode::Enter,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(out_enter.commit_text.as_deref(), Some(gibberish));
        assert!(!out_enter.snapshot.is_composing);

        // 3. Punctuation commits raw text + punctuation and closes composition
        engine.type_ascii(gibberish);
        let out_semi = engine.process_key(KeyEvent {
            code: KeyCode::Char(';'),
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(
            out_semi.commit_text.as_deref(),
            Some("ljajlasdlfjalsdjfljalsjdfljasldfjlkajskf;")
        );
        assert!(!out_semi.snapshot.is_composing);
    }

    #[test]
    fn vmode_numeric_alpha_selection_and_date_no_conflict() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 12);

        // Numeric V-mode switches to a/b/c selection while keeping digits as input
        let snap = engine.type_ascii("v2223442");
        assert!(snap.vmode_alpha_select);
        assert!(snap.page_candidates.len() >= 2);
        let out_b = engine.process_key(KeyEvent {
            code: KeyCode::Char('b'),
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(
            out_b.commit_text.as_deref(),
            Some("贰佰贰拾贰万叁仟肆佰肆拾贰元整")
        );
        assert!(!out_b.snapshot.is_composing);

        // Date suffixes n/y/r still work without conflicting with a..i selection
        let snap_date = engine.type_ascii("v2026n12y26r");
        assert!(snap_date.vmode_alpha_select);
        assert_eq!(snap_date.page_candidates[0].text, "2026年12月26日");
        let out_a = engine.process_key(KeyEvent {
            code: KeyCode::Char('a'),
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(out_a.commit_text.as_deref(), Some("2026年12月26日"));
    }

    #[test]
    fn partial_selection_with_space_continues_composing_remainder() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 13);

        engine.type_ascii("nihao");
        // Find a 1-char partial candidate ("你" / "尼", consumed_bytes == 2)
        let partial_idx = engine
            .candidates
            .iter()
            .position(|c| c.consumed_bytes == 2 && !c.is_full_match)
            .expect("should have partial 1-char candidate for nihao");
        engine.page = partial_idx / engine.page_size;
        engine.highlighted_in_page = partial_idx % engine.page_size;

        // Pressing Space on a partial candidate MUST lock the prefix and continue decoding "hao", NOT commit "你hao"!
        let step1 = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(step1.commit_text, None);
        assert!(step1.snapshot.is_composing);
        assert_eq!(step1.snapshot.raw_input, "hao");
        assert!(!step1.snapshot.page_candidates.is_empty());

        // Pressing Space again commits the chosen remainder combined with the locked prefix
        let step2 = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert!(!step2.snapshot.is_composing);
        let committed = step2.commit_text.expect("second Space should commit full word");
        assert!(
            !committed.chars().any(|c| c.is_ascii_alphabetic()),
            "committed word must be Chinese, got: {committed}"
        );
    }

    #[test]
    fn backspace_after_commit_undoes_learning_and_rq_suggests_date() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.now_override = Some(DateTimeInfo {
            year: 2026,
            month: 12,
            day: 27,
            hour: 3,
            minute: 40,
            second: 0,
            weekday: 0,
        });
        engine.on_focus_change("notepad.exe", 14);

        // Quick date suggestion on "rq" without typing 'v'
        let snap_rq = engine.type_ascii("rq");
        assert!(snap_rq.page_candidates.iter().any(|c| c.text == "2026年12月27日"));
        engine.clear_composition();

        // Commit a word -> learned in UserDict; immediate idle Backspace undoes that learning
        engine.type_ascii("shurufa");
        let out = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(out.commit_text.as_deref(), Some("输入法"));
        assert!(!engine.user_dict.lookup("shu'ru'fa").is_empty());

        assert!(engine.on_idle_backspace());
        assert!(engine.user_dict.lookup("shu'ru'fa").is_empty());
    }

    #[test]
    fn traditional_toggle_and_full_width_conversion_work() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 15);

        // Ctrl+Shift+F MUST NOT be bound by default (protects IDE/browser Global Search)
        let ctrl_shift_f = KeyEvent {
            code: KeyCode::Char('F'),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                alt: false,
                meta: false,
            },
            pressed: true,
        };
        assert!(!engine.would_handle_key(ctrl_shift_f));

        // Explicitly bound Traditional toggle works cleanly (case-insensitive char matching)
        assert!(engine.keymap.bind_global("Ctrl+Alt+Shift+F", Action::ToggleTraditional));
        let toggle_ev = KeyEvent {
            code: KeyCode::Char('F'),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                alt: true,
                meta: false,
            },
            pressed: true,
        };
        assert!(engine.would_handle_key(toggle_ev));
        let toggled = engine.process_key(toggle_ev);
        assert!(toggled.handled);
        assert!(toggled.snapshot.state.traditional);

        // Candidate snapshot and committed text are converted to Traditional
        let snap = engine.type_ascii("shurufa");
        assert_eq!(snap.page_candidates[0].text, "輸入法");
        let committed = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(committed.commit_text.as_deref(), Some("輸入法"));
        // UserDict keeps normalized Simplified entry so S/T learning stays unified
        assert!(engine
            .user_dict
            .lookup("shu'ru'fa")
            .iter()
            .any(|e| e.text == "输入法"));

        // Full-width conversion in English mode & Chinese idle mode
        engine.state_mgr.toggle_full_width();
        engine.state_mgr.toggle_language(); // -> English + full_width
        let a_ev = KeyEvent {
            code: KeyCode::Char('A'),
            modifiers: Modifiers::SHIFT,
            pressed: true,
        };
        assert!(engine.would_handle_key(a_ev));
        let a_out = engine.process_key(a_ev);
        assert_eq!(a_out.commit_text.as_deref(), Some("Ａ"));
        let sp_out = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(sp_out.commit_text.as_deref(), Some("\u{3000}"));
    }

    #[test]
    fn auto_halfwidth_punct_after_digit_and_secure_mode_and_emoji_bypass() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 16);
        engine.state_mgr.toggle_punctuation();
        assert_eq!(engine.state_mgr.current().punctuation, crate::state::PunctuationMode::Chinese);

        // Normal '.' -> Chinese '。'
        let dot_cn = engine.process_key(KeyEvent {
            code: KeyCode::Period,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert_eq!(dot_cn.commit_text.as_deref(), Some("。"));

        // After digit '3', '.' stays half-width (pass-through) for `3.14`
        engine.note_idle_passthrough_key(Some('3'));
        let dot_ev = KeyEvent {
            code: KeyCode::Period,
            modifiers: Modifiers::NONE,
            pressed: true,
        };
        assert!(!engine.would_handle_key(dot_ev));
        let dot_after_num = engine.process_key(dot_ev);
        assert!(!dot_after_num.handled);
        assert_eq!(dot_after_num.commit_text, None);

        // Companion emoji does not displace Top-1..3 Chinese words, and is suppressed in secure mode
        let snap_emoji = engine.type_ascii("duigou");
        assert!(snap_emoji.page_candidates.iter().any(|c| c.text == "✅"));
        engine.clear_composition();

        // Secure mode suppresses self-learning & emoji suggestions
        engine.set_secure_mode(true);
        let snap_sec = engine.type_ascii("duigou");
        assert!(!snap_sec.page_candidates.iter().any(|c| c.text == "✅"));
        engine.clear_composition();

        engine.type_ascii("shurufa");
        let _ = engine.process_key(KeyEvent {
            code: KeyCode::Space,
            modifiers: Modifiers::NONE,
            pressed: true,
        });
        assert!(engine.user_dict.lookup("shu'ru'fa").is_empty());
    }

    #[test]
    fn enter_commit_raw_strips_pinyin_apostrophe_and_keeps_english_contractions() {
        let mut engine = Engine::new(build_seed_lexicon(), UserDict::new());
        engine.on_focus_change("notepad.exe", 17);

        // Multi-syllable pinyin without user-typed apostrophe -> Enter commits clean ASCII without `'`
        let snap1 = engine.type_ascii("shurufa");
        assert!(snap1.preedit.contains('\''));
        let enter_ev = KeyEvent {
            code: KeyCode::Enter,
            modifiers: Modifiers::NONE,
            pressed: true,
        };
        let out1 = engine.process_key(enter_ev);
        assert_eq!(out1.commit_text.as_deref(), Some("shurufa"));

        // Explicit pinyin separator `yu'e` -> Enter strips separator `'`
        engine.type_ascii("yu'e");
        let out2 = engine.process_key(enter_ev);
        assert_eq!(out2.commit_text.as_deref(), Some("yue"));

        // Genuine English contraction `don't` -> Enter preserves `'`
        engine.type_ascii("don't");
        let out3 = engine.process_key(enter_ev);
        assert_eq!(out3.commit_text.as_deref(), Some("don't"));
    }

    #[test]
    fn simplified_mode_filters_traditional_only_candidates_and_keeps_standard_simplified() {
        let mut lex = build_seed_lexicon();
        lex.add_word("詞", "ci", -2.5, false);
        lex.add_word("词", "ci", -3.0, false);
        lex.add_word("於", "yu", -2.6, false);
        lex.add_word("于", "yu", -2.9, false);
        lex.add_word("鐘", "zhong", -2.5, false);
        lex.add_word("钟", "zhong", -2.8, false);
        lex.add_word("哪吒", "ne'zha", -3.0, false);
        lex.add_word("著名", "zhu'ming", -3.0, false);
        lex.add_word("覆盖", "fu'gai", -3.0, false);
        lex.finalize();

        let mut engine = Engine::new(lex, UserDict::new());
        engine.on_focus_change("notepad.exe", 18);

        // Simplified mode: Traditional-only chars (`詞`, `於`, `鐘`) are hidden completely
        let snap_ci = engine.type_ascii("ci");
        assert!(snap_ci.page_candidates.iter().any(|c| c.text == "词"));
        assert!(!snap_ci.page_candidates.iter().any(|c| c.text == "詞"));

        engine.clear_composition();
        let snap_yu = engine.type_ascii("yu");
        assert!(snap_yu.page_candidates.iter().any(|c| c.text == "于"));
        assert!(!snap_yu.page_candidates.iter().any(|c| c.text == "於"));

        engine.clear_composition();
        let snap_zhong = engine.type_ascii("zhong");
        assert!(snap_zhong.page_candidates.iter().any(|c| c.text == "钟"));
        assert!(!snap_zhong.page_candidates.iter().any(|c| c.text == "鐘"));

        // Standard Simplified words containing `吒` / `著` / `覆` must remain intact
        for (py, expected) in [("nezha", "哪吒"), ("zhuming", "著名"), ("fugai", "覆盖")] {
            engine.clear_composition();
            let s = engine.type_ascii(py);
            assert!(
                s.page_candidates.iter().any(|c| c.text == expected),
                "expected standard Simplified word {expected} for {py}"
            );
        }

        // Explicitly switching to Traditional mode restores Traditional output
        engine.clear_composition();
        engine.state_mgr.toggle_traditional();
        let snap_trad = engine.type_ascii("ci");
        assert!(snap_trad.page_candidates.iter().any(|c| c.text == "詞"));
    }
}
