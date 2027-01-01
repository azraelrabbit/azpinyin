use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use azpinyin_core::{
    Action, DecoderConfig, Engine, FuzzyConfig, InputState, KeyCode, Keymap, LanguageMode,
    PunctuationMode, StateScope, TraditionalStyle,
};

use crate::theme::{CandidateLayout, ColorRgba, Theme};

/// Complete user configuration persisted cleanly as human-editable `config.toml` (zero external deps).
#[derive(Debug, Clone, PartialEq)]
pub struct AppConfig {
    // --- General & State Persistence ---
    pub state_scope: StateScope,
    pub default_language: LanguageMode,
    pub default_punctuation: PunctuationMode,
    pub default_traditional: bool,
    pub traditional_style: TraditionalStyle,
    pub page_size: usize,

    // --- Decoder, Pinyin & Learning ---
    pub enable_jianpin: bool,
    pub enable_mixed_english: bool,
    pub enable_auto_correct: bool,
    pub auto_space_cn_en: bool,
    pub enable_dynamic_rank: bool,
    pub enable_self_learning: bool,
    pub enable_vmode: bool,
    pub enable_emoji_suggestions: bool,
    pub auto_halfwidth_punct_after_digit: bool,
    /// Selected `.gram` language model: `"auto"` (prefer Wanxiang), `"none"` (off), filename, or absolute path.
    pub gram_model: String,
    pub fuzzy: FuzzyConfig,

    // --- Keybindings & Navigation (Microsoft Pinyin parity + customization) ---
    pub key_toggle_punctuation: String,
    pub key_toggle_traditional: String,
    pub toggle_lang_ctrl_space: bool,
    pub toggle_lang_ctrl_shift: bool,
    pub toggle_lang_shift: bool,
    pub toggle_lang_ctrl: bool,
    pub toggle_fullwidth_shift_space: bool,
    pub page_comma_period: bool,
    pub page_minus_equal: bool,
    pub page_brackets: bool,
    /// Word-to-char selection ("minus_equal" | "brackets" | "none")
    pub word_to_char_mode: String,
    pub key_delete_candidate: String,

    // --- Appearance / Theme ---
    pub theme_preset: String,
    pub layout: CandidateLayout,
    pub show_preedit_in_popup: bool,
    pub font_family: String,
    pub font_size: f32,
    pub corner_radius: f32,
    pub custom_background: Option<String>,
    pub custom_highlight_bg: Option<String>,
    pub custom_text: Option<String>,

    // --- Per-App Initial Rules (process_name/bundle_id -> "en" | "zh") ---
    pub app_rules: BTreeMap<String, String>,

    // --- User Custom Phrases (direct code in pinyin mode -> expansion) ---
    pub custom_phrases: BTreeMap<String, String>,

    // --- V-Mode Custom Snippets (trigger_without_v -> expansion) ---
    pub vmode_snippets: BTreeMap<String, String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut app_rules = BTreeMap::new();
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
            "com.mitchellh.ghostty",
            "net.kovidgoyal.kitty",
            "com.github.wez.wezterm",
            "dev.warp.warp-stable",
            "dev.zed.zed",
            "com.microsoft.vscode",
            // Linux terminals & IDEs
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
            app_rules.insert(app.to_string(), "en".to_string());
        }

        let mut custom_phrases = BTreeMap::new();
        custom_phrases.insert("azpy".to_string(), "azpinyin".to_string());

        let mut vmode_snippets = BTreeMap::new();
        vmode_snippets.insert("az".to_string(), "azpinyin".to_string());

        Self {
            state_scope: StateScope::PerWindow,
            default_language: LanguageMode::Chinese,
            default_punctuation: PunctuationMode::English,
            default_traditional: false,
            traditional_style: TraditionalStyle::Standard,
            page_size: 5,
            enable_jianpin: true,
            enable_mixed_english: true,
            enable_auto_correct: true,
            auto_space_cn_en: true,
            enable_dynamic_rank: true,
            enable_self_learning: true,
            enable_vmode: true,
            enable_emoji_suggestions: true,
            auto_halfwidth_punct_after_digit: true,
            gram_model: "auto".to_string(),
            fuzzy: FuzzyConfig::none(),
            key_toggle_punctuation: "Ctrl+.".to_string(),
            // Disabled by default so we never hijack IDE/browser Global Search (`Ctrl+Shift+F`)
            // and silently flip windows into Traditional Chinese mode.
            key_toggle_traditional: String::new(),
            toggle_lang_ctrl_space: !cfg!(target_os = "linux"),
            toggle_lang_ctrl_shift: cfg!(target_os = "macos"),
            toggle_lang_shift: cfg!(target_os = "linux"),
            toggle_lang_ctrl: false,
            toggle_fullwidth_shift_space: false,
            page_comma_period: true,
            page_minus_equal: false,
            page_brackets: false,
            word_to_char_mode: "minus_equal".to_string(),
            key_delete_candidate: "Ctrl+Delete".to_string(),
            theme_preset: "fluent_dark".to_string(),
            layout: CandidateLayout::Horizontal,
            show_preedit_in_popup: false,
            font_family: if cfg!(target_os = "macos") {
                "PingFang SC".to_string()
            } else if cfg!(target_os = "linux") {
                "Noto Sans CJK SC".to_string()
            } else {
                "Microsoft YaHei UI".to_string()
            },
            font_size: 16.0,
            corner_radius: 10.0,
            custom_background: None,
            custom_highlight_bg: None,
            custom_text: None,
            app_rules,
            custom_phrases,
            vmode_snippets,
        }
    }
}

impl AppConfig {
    /// Resolve active `Theme` by applying preset + layout/font/color overrides.
    pub fn resolved_theme(&self) -> Theme {
        let mut t = Theme::preset(&self.theme_preset);
        t.layout = self.layout;
        t.show_preedit_in_popup = self.show_preedit_in_popup;
        if !self.font_family.trim().is_empty() {
            t.font_family = self.font_family.clone();
        }
        t.font_size = self.font_size.clamp(11.0, 28.0);
        t.preedit_font_size = (t.font_size * 0.84).max(10.5);
        t.corner_radius = self.corner_radius.clamp(0.0, 20.0);
        if let Some(hex) = self.custom_background.as_deref() {
            if let Some(c) = ColorRgba::parse_hex(hex) {
                t.background = c;
            }
        }
        if let Some(hex) = self.custom_highlight_bg.as_deref() {
            if let Some(c) = ColorRgba::parse_hex(hex) {
                t.highlight_bg = c;
            }
        }
        if let Some(hex) = self.custom_text.as_deref() {
            if let Some(c) = ColorRgba::parse_hex(hex) {
                t.text = c;
            }
        }
        t
    }

    /// Apply this configuration live onto a running `azpinyin_core::Engine`.
    pub fn apply_to_engine(&self, engine: &mut Engine) {
        engine.page_size = self.page_size.clamp(3, 9);
        engine.enable_self_learning = self.enable_self_learning;
        engine.enable_vmode = self.enable_vmode;
        engine.enable_emoji_suggestions = self.enable_emoji_suggestions;
        engine.auto_halfwidth_punct_after_digit = self.auto_halfwidth_punct_after_digit;
        engine.traditional_style = self.traditional_style;
        engine.decoder_cfg = DecoderConfig {
            fuzzy: self.fuzzy.clone(),
            enable_jianpin: self.enable_jianpin,
            enable_mixed_english: self.enable_mixed_english,
            enable_auto_correct: self.enable_auto_correct,
            enable_dynamic_rank: self.enable_dynamic_rank,
            auto_space_cn_en: self.auto_space_cn_en,
        };

        let default_state = InputState {
            language: self.default_language,
            punctuation: self.default_punctuation,
            full_width: false,
            traditional: self.default_traditional,
        };
        let mut normalized_rules = std::collections::HashMap::with_capacity(self.app_rules.len());
        for (app, mode) in &self.app_rules {
            let lang = if mode.eq_ignore_ascii_case("en") {
                LanguageMode::English
            } else {
                LanguageMode::Chinese
            };
            normalized_rules.insert(
                app.to_ascii_lowercase(),
                InputState {
                    language: lang,
                    punctuation: self.default_punctuation,
                    full_width: false,
                    traditional: self.default_traditional,
                },
            );
        }
        engine
            .state_mgr
            .apply_config_defaults(self.state_scope, default_state, normalized_rules);

        // Rebuild keymap cleanly from defaults + user bindings
        let mut km = Keymap::default();
        km.global_bindings.clear();
        if !self.key_toggle_punctuation.trim().is_empty() {
            km.bind_global(&self.key_toggle_punctuation, Action::TogglePunctuation);
        }
        if !self.key_toggle_traditional.trim().is_empty() {
            km.bind_global(&self.key_toggle_traditional, Action::ToggleTraditional);
        }
        if self.toggle_lang_ctrl_space {
            km.bind_global("Ctrl+Space", Action::ToggleLanguage);
        }
        if self.toggle_fullwidth_shift_space {
            km.bind_global("Shift+Space", Action::ToggleFullWidth);
        }

        km.tap_modifier_bindings.clear();
        km.ctrl_shift_action = if self.toggle_lang_ctrl_shift {
            Some(Action::ToggleLanguage)
        } else {
            None
        };
        if self.toggle_lang_shift {
            km.tap_modifier_bindings
                .insert(KeyCode::LeftShift, Action::ToggleLanguage);
            km.tap_modifier_bindings
                .insert(KeyCode::RightShift, Action::ToggleLanguage);
        }
        if self.toggle_lang_ctrl {
            km.tap_modifier_bindings
                .insert(KeyCode::LeftCtrl, Action::ToggleLanguage);
            km.tap_modifier_bindings
                .insert(KeyCode::RightCtrl, Action::ToggleLanguage);
        }

        // Reset optional paging/word-to-char keys first (PgUp/PgDn stay always bound)
        km.composing_bindings.retain(|k, _| {
            !matches!(
                k.code,
                KeyCode::Comma
                    | KeyCode::Period
                    | KeyCode::Minus
                    | KeyCode::Equal
                    | KeyCode::LeftBracket
                    | KeyCode::RightBracket
            )
        });

        if self.page_comma_period {
            km.bind_composing(",", Action::PagePrev);
            km.bind_composing(".", Action::PageNext);
        }
        if self.page_minus_equal && self.word_to_char_mode != "minus_equal" {
            km.bind_composing("-", Action::PagePrev);
            km.bind_composing("=", Action::PageNext);
        }
        if self.page_brackets && self.word_to_char_mode != "brackets" {
            km.bind_composing("[", Action::PagePrev);
            km.bind_composing("]", Action::PageNext);
        }

        match self.word_to_char_mode.as_str() {
            "minus_equal" => {
                km.bind_composing("-", Action::SelectFirstChar);
                km.bind_composing("=", Action::SelectLastChar);
            }
            "brackets" => {
                km.bind_composing("[", Action::SelectFirstChar);
                km.bind_composing("]", Action::SelectLastChar);
            }
            _ => {}
        }

        if !self.key_delete_candidate.trim().is_empty() {
            km.bind_composing(&self.key_delete_candidate, Action::DeleteUserCandidate);
        }
        engine.keymap = km;

        engine.custom_phrases.clear();
        for (k, v) in &self.custom_phrases {
            engine.custom_phrases.insert(k.to_ascii_lowercase(), v.clone());
        }

        engine.vmode.custom_snippets.clear();
        for (k, v) in &self.vmode_snippets {
            engine.vmode.add_snippet(k.clone(), v.clone());
        }
    }

    pub fn to_toml(&self) -> String {
        let mut s = String::new();
        s.push_str("# azpinyin configuration\n\n");

        s.push_str("[general]\n");
        let scope = match self.state_scope {
            StateScope::PerWindow => "per_window",
            StateScope::PerApp => "per_app",
            StateScope::Global => "global",
        };
        let lang = match self.default_language {
            LanguageMode::Chinese => "chinese",
            LanguageMode::English => "english",
        };
        let punct = match self.default_punctuation {
            PunctuationMode::English => "english",
            PunctuationMode::Chinese => "chinese",
        };
        s.push_str(&format!("state_scope = \"{scope}\"\n"));
        s.push_str(&format!("default_language = \"{lang}\"\n"));
        s.push_str(&format!("default_punctuation = \"{punct}\"\n"));
        s.push_str(&format!("default_traditional = {}\n", self.default_traditional));
        s.push_str(&format!(
            "traditional_style = \"{}\"\n",
            self.traditional_style.as_str()
        ));
        s.push_str(&format!("page_size = {}\n\n", self.page_size));

        s.push_str("[pinyin]\n");
        s.push_str(&format!("enable_jianpin = {}\n", self.enable_jianpin));
        s.push_str(&format!("enable_mixed_english = {}\n", self.enable_mixed_english));
        s.push_str(&format!("enable_auto_correct = {}\n", self.enable_auto_correct));
        s.push_str(&format!("auto_space_cn_en = {}\n", self.auto_space_cn_en));
        s.push_str(&format!("enable_dynamic_rank = {}\n", self.enable_dynamic_rank));
        s.push_str(&format!("enable_self_learning = {}\n", self.enable_self_learning));
        s.push_str(&format!("enable_vmode = {}\n", self.enable_vmode));
        s.push_str(&format!("enable_emoji_suggestions = {}\n", self.enable_emoji_suggestions));
        s.push_str(&format!("auto_halfwidth_punct_after_digit = {}\n", self.auto_halfwidth_punct_after_digit));
        s.push_str(&format!("gram_model = \"{}\"\n\n", esc(&self.gram_model)));

        s.push_str("[fuzzy]\n");
        s.push_str(&format!("z_zh = {}\n", self.fuzzy.z_zh));
        s.push_str(&format!("c_ch = {}\n", self.fuzzy.c_ch));
        s.push_str(&format!("s_sh = {}\n", self.fuzzy.s_sh));
        s.push_str(&format!("l_n = {}\n", self.fuzzy.l_n));
        s.push_str(&format!("f_h = {}\n", self.fuzzy.f_h));
        s.push_str(&format!("r_l = {}\n", self.fuzzy.r_l));
        s.push_str(&format!("an_ang = {}\n", self.fuzzy.an_ang));
        s.push_str(&format!("en_eng = {}\n", self.fuzzy.en_eng));
        s.push_str(&format!("in_ing = {}\n", self.fuzzy.in_ing));
        s.push_str(&format!("ian_iang = {}\n", self.fuzzy.ian_iang));
        s.push_str(&format!("uan_uang = {}\n\n", self.fuzzy.uan_uang));

        s.push_str("[keymap]\n");
        s.push_str(&format!("toggle_punctuation = \"{}\"\n", esc(&self.key_toggle_punctuation)));
        s.push_str(&format!("toggle_traditional = \"{}\"\n", esc(&self.key_toggle_traditional)));
        s.push_str(&format!(
            "toggle_lang_ctrl_space = {}\n",
            self.toggle_lang_ctrl_space
        ));
        s.push_str(&format!(
            "toggle_lang_ctrl_shift = {}\n",
            self.toggle_lang_ctrl_shift
        ));
        s.push_str(&format!("toggle_lang_shift = {}\n", self.toggle_lang_shift));
        s.push_str(&format!("toggle_lang_ctrl = {}\n", self.toggle_lang_ctrl));
        s.push_str(&format!("toggle_fullwidth_shift_space = {}\n", self.toggle_fullwidth_shift_space));
        s.push_str(&format!("page_comma_period = {}\n", self.page_comma_period));
        s.push_str(&format!("page_minus_equal = {}\n", self.page_minus_equal));
        s.push_str(&format!("page_brackets = {}\n", self.page_brackets));
        s.push_str(&format!("word_to_char_mode = \"{}\"\n", esc(&self.word_to_char_mode)));
        s.push_str(&format!("delete_candidate = \"{}\"\n\n", esc(&self.key_delete_candidate)));

        s.push_str("[theme]\n");
        s.push_str(&format!("preset = \"{}\"\n", esc(&self.theme_preset)));
        s.push_str(&format!("layout = \"{}\"\n", self.layout.as_str()));
        s.push_str(&format!("show_preedit_in_popup = {}\n", self.show_preedit_in_popup));
        s.push_str(&format!("font_family = \"{}\"\n", esc(&self.font_family)));
        s.push_str(&format!("font_size = {:.1}\n", self.font_size));
        s.push_str(&format!("corner_radius = {:.1}\n", self.corner_radius));
        if let Some(bg) = &self.custom_background {
            s.push_str(&format!("custom_background = \"{}\"\n", esc(bg)));
        }
        if let Some(hl) = &self.custom_highlight_bg {
            s.push_str(&format!("custom_highlight_bg = \"{}\"\n", esc(hl)));
        }
        if let Some(tx) = &self.custom_text {
            s.push_str(&format!("custom_text = \"{}\"\n", esc(tx)));
        }
        s.push('\n');

        s.push_str("[app_rules]\n");
        for (app, mode) in &self.app_rules {
            s.push_str(&format!("\"{}\" = \"{}\"\n", esc(app), esc(mode)));
        }
        s.push('\n');

        s.push_str("[custom_phrases]\n");
        for (k, v) in &self.custom_phrases {
            s.push_str(&format!("\"{}\" = \"{}\"\n", esc(k), esc(v)));
        }
        s.push('\n');

        s.push_str("[vmode_snippets]\n");
        for (k, v) in &self.vmode_snippets {
            s.push_str(&format!("\"{}\" = \"{}\"\n", esc(k), esc(v)));
        }

        s
    }

    pub fn from_toml(input: &str) -> Self {
        let mut cfg = Self::default();
        let mut section = String::new();
        let mut cleared_app_rules = false;
        let mut cleared_phrases = false;
        let mut cleared_snippets = false;

        for raw_line in input.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                if section == "app_rules" && !cleared_app_rules {
                    cfg.app_rules.clear();
                    cleared_app_rules = true;
                }
                if section == "custom_phrases" && !cleared_phrases {
                    cfg.custom_phrases.clear();
                    cleared_phrases = true;
                }
                if section == "vmode_snippets" && !cleared_snippets {
                    cfg.vmode_snippets.clear();
                    cleared_snippets = true;
                }
                continue;
            }
            let Some((raw_k, raw_v)) = line.split_once('=') else {
                continue;
            };
            let key = unquote(raw_k.trim());
            let val = unquote(raw_v.trim());

            match section.as_str() {
                "general" => match key.as_str() {
                    "state_scope" => {
                        cfg.state_scope = match val.as_str() {
                            "per_app" => StateScope::PerApp,
                            "global" => StateScope::Global,
                            _ => StateScope::PerWindow,
                        };
                    }
                    "default_language" => {
                        cfg.default_language = if val == "english" {
                            LanguageMode::English
                        } else {
                            LanguageMode::Chinese
                        };
                    }
                    "default_punctuation" => {
                        cfg.default_punctuation = if val == "chinese" {
                            PunctuationMode::Chinese
                        } else {
                            PunctuationMode::English
                        };
                    }
                    "default_traditional" => {
                        cfg.default_traditional = parse_bool(&val, cfg.default_traditional)
                    }
                    "traditional_style" => {
                        cfg.traditional_style = TraditionalStyle::parse(&val);
                    }
                    "page_size" => {
                        if let Ok(n) = val.parse::<usize>() {
                            cfg.page_size = n.clamp(3, 9);
                        }
                    }
                    _ => {}
                },
                "pinyin" => match key.as_str() {
                    "enable_jianpin" => cfg.enable_jianpin = parse_bool(&val, cfg.enable_jianpin),
                    "enable_mixed_english" => {
                        cfg.enable_mixed_english = parse_bool(&val, cfg.enable_mixed_english)
                    }
                    "enable_auto_correct" => {
                        cfg.enable_auto_correct = parse_bool(&val, cfg.enable_auto_correct)
                    }
                    "auto_space_cn_en" => {
                        cfg.auto_space_cn_en = parse_bool(&val, cfg.auto_space_cn_en)
                    }
                    "enable_dynamic_rank" => {
                        cfg.enable_dynamic_rank = parse_bool(&val, cfg.enable_dynamic_rank)
                    }
                    "enable_self_learning" => {
                        cfg.enable_self_learning = parse_bool(&val, cfg.enable_self_learning)
                    }
                    "enable_vmode" => cfg.enable_vmode = parse_bool(&val, cfg.enable_vmode),
                    "enable_emoji_suggestions" => {
                        cfg.enable_emoji_suggestions =
                            parse_bool(&val, cfg.enable_emoji_suggestions)
                    }
                    "auto_halfwidth_punct_after_digit" => {
                        cfg.auto_halfwidth_punct_after_digit =
                            parse_bool(&val, cfg.auto_halfwidth_punct_after_digit)
                    }
                    "gram_model" => {
                        cfg.gram_model = if val.trim().is_empty() {
                            "auto".to_string()
                        } else {
                            val
                        };
                    }
                    _ => {}
                },
                "fuzzy" => match key.as_str() {
                    "z_zh" => cfg.fuzzy.z_zh = parse_bool(&val, cfg.fuzzy.z_zh),
                    "c_ch" => cfg.fuzzy.c_ch = parse_bool(&val, cfg.fuzzy.c_ch),
                    "s_sh" => cfg.fuzzy.s_sh = parse_bool(&val, cfg.fuzzy.s_sh),
                    "l_n" => cfg.fuzzy.l_n = parse_bool(&val, cfg.fuzzy.l_n),
                    "f_h" => cfg.fuzzy.f_h = parse_bool(&val, cfg.fuzzy.f_h),
                    "r_l" => cfg.fuzzy.r_l = parse_bool(&val, cfg.fuzzy.r_l),
                    "an_ang" => cfg.fuzzy.an_ang = parse_bool(&val, cfg.fuzzy.an_ang),
                    "en_eng" => cfg.fuzzy.en_eng = parse_bool(&val, cfg.fuzzy.en_eng),
                    "in_ing" => cfg.fuzzy.in_ing = parse_bool(&val, cfg.fuzzy.in_ing),
                    "ian_iang" => cfg.fuzzy.ian_iang = parse_bool(&val, cfg.fuzzy.ian_iang),
                    "uan_uang" => cfg.fuzzy.uan_uang = parse_bool(&val, cfg.fuzzy.uan_uang),
                    _ => {}
                },
                "keymap" => match key.as_str() {
                    "toggle_punctuation" => cfg.key_toggle_punctuation = val,
                    "toggle_traditional" => cfg.key_toggle_traditional = val,
                    "toggle_lang_ctrl_space" => {
                        cfg.toggle_lang_ctrl_space = parse_bool(&val, cfg.toggle_lang_ctrl_space)
                    }
                    "toggle_lang_ctrl_shift" => {
                        cfg.toggle_lang_ctrl_shift = parse_bool(&val, cfg.toggle_lang_ctrl_shift)
                    }
                    "toggle_lang_shift" => {
                        cfg.toggle_lang_shift = parse_bool(&val, cfg.toggle_lang_shift)
                    }
                    "toggle_lang_ctrl" => {
                        cfg.toggle_lang_ctrl = parse_bool(&val, cfg.toggle_lang_ctrl)
                    }
                    "toggle_fullwidth_shift_space" => {
                        cfg.toggle_fullwidth_shift_space =
                            parse_bool(&val, cfg.toggle_fullwidth_shift_space)
                    }
                    "page_comma_period" => {
                        cfg.page_comma_period = parse_bool(&val, cfg.page_comma_period)
                    }
                    "page_minus_equal" => {
                        cfg.page_minus_equal = parse_bool(&val, cfg.page_minus_equal)
                    }
                    "page_brackets" => cfg.page_brackets = parse_bool(&val, cfg.page_brackets),
                    "word_to_char_mode" => cfg.word_to_char_mode = val,
                    "delete_candidate" => cfg.key_delete_candidate = val,
                    _ => {}
                },
                "theme" => match key.as_str() {
                    "preset" => cfg.theme_preset = val,
                    "layout" => cfg.layout = CandidateLayout::parse(&val),
                    "show_preedit_in_popup" => {
                        cfg.show_preedit_in_popup = parse_bool(&val, cfg.show_preedit_in_popup)
                    }
                    "font_family" => cfg.font_family = val,
                    "font_size" => {
                        if let Ok(f) = val.parse::<f32>() {
                            cfg.font_size = f.clamp(11.0, 28.0);
                        }
                    }
                    "corner_radius" => {
                        if let Ok(f) = val.parse::<f32>() {
                            cfg.corner_radius = f.clamp(0.0, 20.0);
                        }
                    }
                    "custom_background" => cfg.custom_background = non_empty(val),
                    "custom_highlight_bg" => cfg.custom_highlight_bg = non_empty(val),
                    "custom_text" => cfg.custom_text = non_empty(val),
                    _ => {}
                },
                "app_rules" => {
                    if !key.is_empty() {
                        cfg.app_rules.insert(key.to_ascii_lowercase(), val);
                    }
                }
                "custom_phrases" => {
                    if !key.is_empty() {
                        cfg.custom_phrases.insert(key.to_ascii_lowercase(), val);
                    }
                }
                "vmode_snippets" => {
                    if !key.is_empty() {
                        cfg.vmode_snippets.insert(key.to_ascii_lowercase(), val);
                    }
                }
                _ => {}
            }
        }

        cfg
    }

    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, self.to_toml())?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(tmp, path)
    }
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn unquote(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        trimmed.to_string()
    }
}

fn parse_bool(s: &str, fallback: bool) -> bool {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => true,
        "false" | "0" | "no" | "off" => false,
        _ => fallback,
    }
}

fn non_empty(s: String) -> Option<String> {
    if s.trim().is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_roundtrip_preserves_all_fields() {
        let mut cfg = AppConfig::default();
        cfg.state_scope = StateScope::PerApp;
        cfg.default_traditional = true;
        cfg.traditional_style = TraditionalStyle::Taiwan;
        cfg.page_size = 7;
        cfg.enable_auto_correct = false;
        cfg.enable_dynamic_rank = false;
        cfg.enable_self_learning = false;
        cfg.enable_vmode = false;
        cfg.gram_model = "wanxiang-lts-zh-hans.gram".to_string();
        cfg.fuzzy.z_zh = true;
        cfg.fuzzy.an_ang = true;
        cfg.toggle_lang_ctrl_shift = true;
        cfg.toggle_lang_shift = true;
        cfg.page_brackets = true;
        cfg.word_to_char_mode = "brackets".to_string();
        cfg.key_toggle_punctuation = "Ctrl+;".to_string();
        cfg.key_toggle_traditional = "Ctrl+Alt+F".to_string();
        cfg.theme_preset = "tokyo_night".to_string();
        cfg.layout = CandidateLayout::Vertical;
        cfg.custom_highlight_bg = Some("#FF6B6B".to_string());
        cfg.app_rules.insert("wezterm.exe".to_string(), "en".to_string());
        cfg.custom_phrases
            .insert("myemail".to_string(), "dev@example.com".to_string());
        cfg.vmode_snippets
            .insert("mail".to_string(), "dev@example.com".to_string());

        let toml = cfg.to_toml();
        let parsed = AppConfig::from_toml(&toml);
        assert_eq!(cfg, parsed);
    }
}
