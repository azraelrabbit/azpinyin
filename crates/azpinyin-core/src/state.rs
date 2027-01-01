use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageMode {
    Chinese,
    English,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PunctuationMode {
    English,
    Chinese,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateScope {
    /// Remember language & punctuation independently for each window handle (solves Windows TSF reset bug).
    PerWindow,
    /// Remember per application process / bundle ID.
    PerApp,
    /// Single global state across all windows.
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputState {
    pub language: LanguageMode,
    pub punctuation: PunctuationMode,
    pub full_width: bool,
    pub traditional: bool,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            language: LanguageMode::Chinese,
            // Default to English punctuation even in Chinese mode (user preference)
            punctuation: PunctuationMode::English,
            full_width: false,
            traditional: false,
        }
    }
}

/// Convert a printable ASCII character (`0x20..=0x7E`) into its Unicode full-width equivalent.
pub fn to_full_width_char(ch: char) -> Option<char> {
    match ch {
        ' ' => Some('\u{3000}'),
        '!'..='~' => char::from_u32(ch as u32 + 0xFEE0),
        _ => None,
    }
}

/// Convert all printable ASCII characters inside a string to full-width Unicode forms.
pub fn to_full_width_str(s: &str) -> String {
    s.chars()
        .map(|c| to_full_width_char(c).unwrap_or(c))
        .collect()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct QuoteTracker {
    double_open: bool,
    single_open: bool,
}

impl QuoteTracker {
    pub fn reset(&mut self) {
        self.double_open = false;
        self.single_open = false;
    }

    pub fn next_double(&mut self) -> &'static str {
        self.double_open = !self.double_open;
        if self.double_open { "“" } else { "”" }
    }

    pub fn next_single(&mut self) -> &'static str {
        self.single_open = !self.single_open;
        if self.single_open { "‘" } else { "’" }
    }
}

#[derive(Debug, Clone)]
pub struct StateManager {
    pub scope: StateScope,
    pub default_state: InputState,
    /// Lowercase app_id (e.g. "code.exe", "windowsterminal.exe", "com.googlecode.iterm2") -> default initial state.
    pub app_rules: HashMap<String, InputState>,
    window_states: HashMap<u64, InputState>,
    app_states: HashMap<String, InputState>,
    global_state: InputState,
    active_app: String,
    active_window: u64,
    quotes: QuoteTracker,
}

impl Default for StateManager {
    fn default() -> Self {
        let mut mgr = Self {
            scope: StateScope::PerWindow,
            default_state: InputState::default(),
            app_rules: HashMap::new(),
            window_states: HashMap::new(),
            app_states: HashMap::new(),
            global_state: InputState::default(),
            active_app: String::new(),
            active_window: 0,
            quotes: QuoteTracker::default(),
        };
        // Sensible programmer defaults: terminals & IDEs start in English mode
        let en_default = InputState {
            language: LanguageMode::English,
            punctuation: PunctuationMode::English,
            full_width: false,
            traditional: false,
        };
        for app in [
            "windowsterminal.exe",
            "pwsh.exe",
            "powershell.exe",
            "cmd.exe",
            "code.exe",
            "zed.exe",
            "wezterm-gui.exe",
            "alacritty.exe",
            "com.googlecode.iterm2",
            "com.apple.terminal",
            "dev.zed.zed",
            "com.microsoft.vscode",
            // Linux terminals & IDEs (Fcitx5 `ic->program()` / Wayland `app_id`)
            "kitty",
            "alacritty",
            "ghostty",
            "wezterm-gui",
            "wezterm",
            "foot",
            "konsole",
            "gnome-terminal-server",
            "org.gnome.terminal",
            "kgx",
            "xfce4-terminal",
            "tilix",
            "terminator",
            "code",
            "code-oss",
            "codium",
            "zed-editor",
            "neovide",
        ] {
            mgr.app_rules.insert(app.to_string(), en_default);
        }
        mgr
    }
}

impl StateManager {
    pub fn set_app_rule(&mut self, app_id: &str, state: InputState) {
        self.app_rules.insert(app_id.to_ascii_lowercase(), state);
    }

    /// Synchronize updated config defaults & app rules into `StateManager`.
    /// - Updates `global_state` and refreshes cached `window_states` / `app_states` whenever
    ///   `scope`, `default_state`, or `app_rules` actually changed (or on initial startup before
    ///   any window has been focused), so changing `default_language` or removing an `app_rules`
    ///   entry in Settings takes effect immediately without restarting.
    /// - Leaves remembered per-window states untouched when only unrelated settings (e.g. theme)
    ///   were reloaded.
    pub fn apply_config_defaults(
        &mut self,
        scope: StateScope,
        default_state: InputState,
        app_rules: HashMap<String, InputState>,
    ) {
        let changed = self.scope != scope
            || self.default_state != default_state
            || self.app_rules != app_rules;
        let cold_boot = self.active_app.is_empty()
            && self.window_states.is_empty()
            && self.app_states.is_empty();

        self.scope = scope;
        self.default_state = default_state;
        self.app_rules = app_rules;

        if changed || cold_boot {
            self.global_state = default_state;
            self.window_states.clear();
            self.app_states.clear();
            if !self.active_app.is_empty() {
                let fallback = self
                    .app_rules
                    .get(&self.active_app)
                    .copied()
                    .unwrap_or(self.default_state);
                match self.scope {
                    StateScope::PerWindow => {
                        self.window_states.insert(self.active_window, fallback);
                    }
                    StateScope::PerApp => {
                        self.app_states.insert(self.active_app.clone(), fallback);
                    }
                    StateScope::Global => {
                        self.global_state = fallback;
                    }
                }
            }
        }
    }

    /// Called by platform frontend (TSF / IMKit) whenever OS focus changes to a window.
    /// Restores the exact previously remembered state without ever clobbering English back to Chinese.
    pub fn on_focus_change(&mut self, app_id: &str, window_id: u64) -> InputState {
        let norm_app = app_id.to_ascii_lowercase();
        self.active_app = norm_app.clone();
        self.active_window = window_id;
        self.quotes.reset();

        let fallback = self
            .app_rules
            .get(&norm_app)
            .copied()
            .unwrap_or(self.default_state);

        match self.scope {
            StateScope::PerWindow => *self.window_states.entry(window_id).or_insert(fallback),
            StateScope::PerApp => *self.app_states.entry(norm_app).or_insert(fallback),
            StateScope::Global => self.global_state,
        }
    }

    pub fn current(&self) -> InputState {
        match self.scope {
            StateScope::PerWindow => self
                .window_states
                .get(&self.active_window)
                .copied()
                .unwrap_or(self.default_state),
            StateScope::PerApp => self
                .app_states
                .get(&self.active_app)
                .copied()
                .unwrap_or(self.default_state),
            StateScope::Global => self.global_state,
        }
    }

    pub fn set_current(&mut self, state: InputState) {
        match self.scope {
            StateScope::PerWindow => {
                self.window_states.insert(self.active_window, state);
            }
            StateScope::PerApp => {
                self.app_states.insert(self.active_app.clone(), state);
            }
            StateScope::Global => {
                self.global_state = state;
            }
        }
    }

    pub fn toggle_language(&mut self) -> InputState {
        let mut s = self.current();
        s.language = match s.language {
            LanguageMode::Chinese => LanguageMode::English,
            LanguageMode::English => LanguageMode::Chinese,
        };
        self.set_current(s);
        s
    }

    pub fn toggle_punctuation(&mut self) -> InputState {
        let mut s = self.current();
        s.punctuation = match s.punctuation {
            PunctuationMode::English => PunctuationMode::Chinese,
            PunctuationMode::Chinese => PunctuationMode::English,
        };
        self.set_current(s);
        s
    }

    pub fn toggle_full_width(&mut self) -> InputState {
        let mut s = self.current();
        s.full_width = !s.full_width;
        self.set_current(s);
        s
    }

    pub fn toggle_traditional(&mut self) -> InputState {
        let mut s = self.current();
        s.traditional = !s.traditional;
        self.set_current(s);
        s
    }

    pub fn active_app(&self) -> &str {
        &self.active_app
    }

    pub fn active_window(&self) -> u64 {
        self.active_window
    }

    /// Map an ASCII punctuation character according to the current language & punctuation mode.
    pub fn map_punctuation(&mut self, ch: char) -> Option<String> {
        let st = self.current();
        if st.language == LanguageMode::English || st.punctuation == PunctuationMode::English {
            return None;
        }
        let mapped = match ch {
            ',' => "，",
            '.' => "。",
            '?' => "？",
            '!' => "！",
            ':' => "：",
            ';' => "；",
            '(' => "（",
            ')' => "）",
            '[' => "【",
            ']' => "】",
            '<' => "《",
            '>' => "》",
            '\\' => "、",
            '^' => "……",
            '_' => "——",
            '$' => "￥",
            '"' => self.quotes.next_double(),
            '\'' => self.quotes.next_single(),
            _ => return None,
        };
        Some(mapped.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_per_window_state_across_switches() {
        let mut mgr = StateManager::default();

        // Browser window 1 starts Chinese + English punctuation
        let s1 = mgr.on_focus_change("chrome.exe", 101);
        assert_eq!(s1.language, LanguageMode::Chinese);
        assert_eq!(s1.punctuation, PunctuationMode::English);

        // User switches window 1 to English and Chinese punctuation
        mgr.toggle_language();
        mgr.toggle_punctuation();
        assert_eq!(mgr.current().language, LanguageMode::English);
        assert_eq!(mgr.current().punctuation, PunctuationMode::Chinese);

        // Switch to another browser window 102 -> still starts Chinese + English punctuation
        let s2 = mgr.on_focus_change("chrome.exe", 102);
        assert_eq!(s2.language, LanguageMode::Chinese);
        assert_eq!(s2.punctuation, PunctuationMode::English);

        // Switch to VSCode -> matches rule, defaults to English
        let s3 = mgr.on_focus_change("Code.exe", 201);
        assert_eq!(s3.language, LanguageMode::English);

        // Switch back to window 101 -> MUST preserve English (never reset to Chinese!)
        let s1_back = mgr.on_focus_change("chrome.exe", 101);
        assert_eq!(s1_back.language, LanguageMode::English);
        assert_eq!(s1_back.punctuation, PunctuationMode::Chinese);
    }

    #[test]
    fn maps_punctuation_only_in_chinese_punct_mode() {
        let mut mgr = StateManager::default();
        mgr.on_focus_change("notepad.exe", 1);
        // Default: Chinese mode + English punctuation
        assert_eq!(mgr.map_punctuation('.'), None);
        assert_eq!(mgr.map_punctuation(','), None);

        // Toggle via Ctrl+.
        mgr.toggle_punctuation();
        assert_eq!(mgr.map_punctuation('.').as_deref(), Some("。"));
        assert_eq!(mgr.map_punctuation(',').as_deref(), Some("，"));
        assert_eq!(mgr.map_punctuation('"').as_deref(), Some("“"));
        assert_eq!(mgr.map_punctuation('"').as_deref(), Some("”"));

        // Switch to English language -> punctuation stays ASCII even if punct flag is Chinese
        mgr.toggle_language();
        assert_eq!(mgr.map_punctuation('.'), None);
    }

    #[test]
    fn apply_config_defaults_updates_language_and_preserves_state_on_noop_reload() {
        let mut mgr = StateManager::default();
        let en_state = InputState {
            language: LanguageMode::English,
            punctuation: PunctuationMode::English,
            full_width: false,
            traditional: false,
        };
        let zh_state = InputState {
            language: LanguageMode::Chinese,
            punctuation: PunctuationMode::English,
            full_width: false,
            traditional: false,
        };

        // Global scope: changing default_language must immediately update global_state
        mgr.apply_config_defaults(StateScope::Global, en_state, HashMap::new());
        assert_eq!(mgr.current().language, LanguageMode::English);
        mgr.apply_config_defaults(StateScope::Global, zh_state, HashMap::new());
        assert_eq!(mgr.current().language, LanguageMode::Chinese);

        // Per-window: removing an app rule that forced English must immediately refresh active window
        let mut rules = HashMap::new();
        rules.insert("com.mitchellh.ghostty".to_string(), en_state);
        mgr.apply_config_defaults(StateScope::PerWindow, zh_state, rules);
        mgr.on_focus_change("com.mitchellh.ghostty", 100);
        assert_eq!(mgr.current().language, LanguageMode::English);

        mgr.apply_config_defaults(StateScope::PerWindow, zh_state, HashMap::new());
        assert_eq!(mgr.current().language, LanguageMode::Chinese);

        // Unrelated reload (same scope/default/rules) must preserve manual per-window toggle
        mgr.toggle_language();
        assert_eq!(mgr.current().language, LanguageMode::English);
        mgr.apply_config_defaults(StateScope::PerWindow, zh_state, HashMap::new());
        assert_eq!(mgr.current().language, LanguageMode::English);
    }
}
