use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        shift: false,
        alt: false,
        meta: false,
    };

    pub const CTRL: Self = Self {
        ctrl: true,
        shift: false,
        alt: false,
        meta: false,
    };

    pub const SHIFT: Self = Self {
        ctrl: false,
        shift: true,
        alt: false,
        meta: false,
    };

    pub fn is_empty(&self) -> bool {
        !self.ctrl && !self.shift && !self.alt && !self.meta
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Char(char),
    Space,
    Enter,
    Backspace,
    Escape,
    Tab,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Delete,
    Period,
    Comma,
    Minus,
    Equal,
    LeftBracket,
    RightBracket,
    LeftShift,
    RightShift,
    LeftCtrl,
    RightCtrl,
    CapsLock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub modifiers: Modifiers,
    pub code: KeyCode,
}

impl KeyChord {
    pub const fn new(modifiers: Modifiers, code: KeyCode) -> Self {
        Self { modifiers, code }
    }

    /// Parse human-readable shortcut strings like `"Ctrl+."`, `"Ctrl+Space"`, `"Shift+Delete"`, `"PageDown"`.
    pub fn parse(spec: &str) -> Option<Self> {
        let mut mods = Modifiers::NONE;
        let parts: Vec<&str> = spec.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();
        if parts.is_empty() {
            return None;
        }
        for &p in &parts[..parts.len() - 1] {
            match p.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => mods.ctrl = true,
                "shift" => mods.shift = true,
                "alt" | "option" => mods.alt = true,
                "meta" | "cmd" | "win" | "super" => mods.meta = true,
                _ => return None,
            }
        }
        let last = parts[parts.len() - 1];
        let code = match last.to_ascii_lowercase().as_str() {
            "space" => KeyCode::Space,
            "enter" | "return" => KeyCode::Enter,
            "backspace" | "bs" => KeyCode::Backspace,
            "esc" | "escape" => KeyCode::Escape,
            "tab" => KeyCode::Tab,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "pageup" | "pgup" => KeyCode::PageUp,
            "pagedown" | "pgdn" => KeyCode::PageDown,
            "delete" | "del" => KeyCode::Delete,
            "." | "period" => KeyCode::Period,
            "," | "comma" => KeyCode::Comma,
            "-" | "minus" => KeyCode::Minus,
            "=" | "equal" => KeyCode::Equal,
            "[" | "leftbracket" | "lbracket" => KeyCode::LeftBracket,
            "]" | "rightbracket" | "rbracket" => KeyCode::RightBracket,
            "lshift" | "leftshift" => KeyCode::LeftShift,
            "rshift" | "rightshift" => KeyCode::RightShift,
            "lctrl" | "leftctrl" => KeyCode::LeftCtrl,
            "rctrl" | "rightctrl" => KeyCode::RightCtrl,
            "capslock" | "caps" => KeyCode::CapsLock,
            s if s.chars().count() == 1 => KeyCode::Char(s.chars().next().unwrap()),
            _ => return None,
        };
        Some(Self {
            modifiers: mods,
            code,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub modifiers: Modifiers,
    pub pressed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ToggleLanguage,
    TogglePunctuation,
    ToggleFullWidth,
    ToggleTraditional,
    CommitSelected,
    CommitRaw,
    SelectCandidate(usize),
    /// 以词定字：上屏当前高亮候选词的首字
    SelectFirstChar,
    /// 以词定字：上屏当前高亮候选词的尾字
    SelectLastChar,
    PagePrev,
    PageNext,
    CursorPrev,
    CursorNext,
    DeleteUserCandidate,
    Backspace,
    Clear,
}

#[derive(Debug, Clone)]
pub struct Keymap {
    /// Global bindings active whether composing or idle (e.g. `Ctrl+.` for punctuation, `Ctrl+Space` for CN/EN).
    pub global_bindings: HashMap<KeyChord, Action>,
    /// Bindings active only while composing text.
    pub composing_bindings: HashMap<KeyChord, Action>,
    /// Tap-only modifier keys (pressed & released with no other key in between), e.g. LeftShift -> ToggleLanguage.
    pub tap_modifier_bindings: HashMap<KeyCode, Action>,
    /// Optional solo `Ctrl+Shift` chord (pressed & released with no other key in between).
    pub ctrl_shift_action: Option<Action>,
    /// Internal tracker for clean Shift-tap detection.
    pending_tap: Option<KeyCode>,
}

impl Default for Keymap {
    fn default() -> Self {
        let mut global_bindings = HashMap::new();
        global_bindings.insert(KeyChord::new(Modifiers::CTRL, KeyCode::Period), Action::TogglePunctuation);
        global_bindings.insert(KeyChord::new(Modifiers::CTRL, KeyCode::Space), Action::ToggleLanguage);
        global_bindings.insert(
            KeyChord::new(
                Modifiers {
                    ctrl: true,
                    shift: true,
                    alt: false,
                    meta: false,
                },
                KeyCode::Char('f'),
            ),
            Action::ToggleTraditional,
        );

        let mut composing_bindings = HashMap::new();
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Space), Action::CommitSelected);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Enter), Action::CommitRaw);
        composing_bindings.insert(KeyChord::new(Modifiers::SHIFT, KeyCode::Enter), Action::CommitRaw);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Backspace), Action::Backspace);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Escape), Action::Clear);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Up), Action::CursorPrev);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Down), Action::CursorNext);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Left), Action::CursorPrev);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Right), Action::CursorNext);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::PageUp), Action::PagePrev);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::PageDown), Action::PageNext);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Minus), Action::PagePrev);
        composing_bindings.insert(KeyChord::new(Modifiers::NONE, KeyCode::Equal), Action::PageNext);
        composing_bindings.insert(KeyChord::new(Modifiers::CTRL, KeyCode::Delete), Action::DeleteUserCandidate);
        composing_bindings.insert(KeyChord::new(Modifiers::SHIFT, KeyCode::Delete), Action::DeleteUserCandidate);
        for (idx, digit) in ('1'..='9').enumerate() {
            composing_bindings.insert(
                KeyChord::new(Modifiers::NONE, KeyCode::Char(digit)),
                Action::SelectCandidate(idx),
            );
        }

        let mut tap_modifier_bindings = HashMap::new();
        tap_modifier_bindings.insert(KeyCode::LeftShift, Action::ToggleLanguage);

        Self {
            global_bindings,
            composing_bindings,
            tap_modifier_bindings,
            ctrl_shift_action: None,
            pending_tap: None,
        }
    }
}

impl Keymap {
    pub fn bind_global(&mut self, spec: &str, action: Action) -> bool {
        if let Some(chord) = KeyChord::parse(spec) {
            self.global_bindings.insert(chord, action);
            true
        } else {
            false
        }
    }

    pub fn bind_composing(&mut self, spec: &str, action: Action) -> bool {
        if let Some(chord) = KeyChord::parse(spec) {
            self.composing_bindings.insert(chord, action);
            true
        } else {
            false
        }
    }

    /// Resolve a key press/release into an `Action` if bound.
    pub fn resolve(&mut self, event: KeyEvent, is_composing: bool) -> Option<Action> {
        // Handle tap-only modifiers cleanly (e.g. solo Shift press+release toggles CN/EN,
        // while Shift+A cancels the tap and passes 'A' normally).
        if self.tap_modifier_bindings.contains_key(&event.code) {
            if event.pressed {
                if self.pending_tap.is_none() {
                    self.pending_tap = Some(event.code);
                }
                return None;
            } else {
                let fired = self.pending_tap.take() == Some(event.code);
                if fired {
                    return self.tap_modifier_bindings.get(&event.code).copied();
                }
                return None;
            }
        }

        // Any other key press cancels pending modifier tap
        if event.pressed {
            self.pending_tap = None;
        } else {
            return None;
        }

        let norm_code = if event.modifiers.ctrl || event.modifiers.alt || event.modifiers.meta {
            match event.code {
                KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
                other => other,
            }
        } else {
            event.code
        };
        let chord = KeyChord::new(event.modifiers, norm_code);
        if let Some(&action) = self.global_bindings.get(&chord) {
            return Some(action);
        }
        if is_composing {
            if let Some(&action) = self.composing_bindings.get(&chord) {
                return Some(action);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_tap_vs_shift_combo() {
        let mut km = Keymap::default();
        // Solo LeftShift tap -> ToggleLanguage on release
        assert_eq!(
            km.resolve(
                KeyEvent {
                    code: KeyCode::LeftShift,
                    modifiers: Modifiers::SHIFT,
                    pressed: true,
                },
                false
            ),
            None
        );
        assert_eq!(
            km.resolve(
                KeyEvent {
                    code: KeyCode::LeftShift,
                    modifiers: Modifiers::NONE,
                    pressed: false,
                },
                false
            ),
            Some(Action::ToggleLanguage)
        );

        // LeftShift + 'a' -> NOT ToggleLanguage
        km.resolve(
            KeyEvent {
                code: KeyCode::LeftShift,
                modifiers: Modifiers::SHIFT,
                pressed: true,
            },
            false,
        );
        km.resolve(
            KeyEvent {
                code: KeyCode::Char('A'),
                modifiers: Modifiers::SHIFT,
                pressed: true,
            },
            false,
        );
        assert_eq!(
            km.resolve(
                KeyEvent {
                    code: KeyCode::LeftShift,
                    modifiers: Modifiers::NONE,
                    pressed: false,
                },
                false
            ),
            None
        );
    }

    #[test]
    fn custom_shortcut_binding_works() {
        let mut km = Keymap::default();
        assert_eq!(
            km.resolve(
                KeyEvent {
                    code: KeyCode::Period,
                    modifiers: Modifiers::CTRL,
                    pressed: true,
                },
                false
            ),
            Some(Action::TogglePunctuation)
        );
        assert!(km.bind_global("Ctrl+;", Action::TogglePunctuation));
        assert_eq!(
            km.resolve(
                KeyEvent {
                    code: KeyCode::Char(';'),
                    modifiers: Modifiers::CTRL,
                    pressed: true,
                },
                false
            ),
            Some(Action::TogglePunctuation)
        );
    }
}
