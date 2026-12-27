#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Parse `#RRGGBB` or `#RRGGBBAA`.
    pub fn parse_hex(s: &str) -> Option<Self> {
        let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
        match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self::rgb(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(Self::rgba(r, g, b, a))
            }
            _ => None,
        }
    }

    pub fn to_hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn to_f32_rgba(&self) -> (f32, f32, f32, f32) {
        (
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateLayout {
    Horizontal,
    Vertical,
}

impl CandidateLayout {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "vertical" | "v" => Self::Vertical,
            _ => Self::Horizontal,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub layout: CandidateLayout,
    pub show_preedit_in_popup: bool,
    pub font_family: String,
    pub font_size: f32,
    pub preedit_font_size: f32,
    pub corner_radius: f32,
    pub item_radius: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub item_gap: f32,
    pub background: ColorRgba,
    pub border: ColorRgba,
    pub text: ColorRgba,
    pub preedit_text: ColorRgba,
    pub comment_text: ColorRgba,
    pub highlight_bg: ColorRgba,
    pub highlight_text: ColorRgba,
    pub badge_bg: ColorRgba,
    pub badge_text: ColorRgba,
}

fn default_ui_font() -> String {
    if cfg!(target_os = "macos") {
        "PingFang SC".to_string()
    } else {
        "Microsoft YaHei UI".to_string()
    }
}

impl Theme {
    pub fn preset(id: &str) -> Self {
        match id.trim().to_ascii_lowercase().as_str() {
            "fluent_light" => Self::fluent_light(),
            "tokyo_night" => Self::tokyo_night(),
            "catppuccin_latte" => Self::catppuccin_latte(),
            _ => Self::fluent_dark(),
        }
    }

    pub fn all_presets() -> Vec<Self> {
        vec![
            Self::fluent_dark(),
            Self::fluent_light(),
            Self::tokyo_night(),
            Self::catppuccin_latte(),
        ]
    }

    pub fn fluent_dark() -> Self {
        Self {
            id: "fluent_dark".to_string(),
            name: "Fluent Dark".to_string(),
            layout: CandidateLayout::Horizontal,
            show_preedit_in_popup: false,
            font_family: default_ui_font(),
            font_size: 16.0,
            preedit_font_size: 13.5,
            corner_radius: 10.0,
            item_radius: 6.0,
            padding_x: 12.0,
            padding_y: 9.0,
            item_gap: 10.0,
            background: ColorRgba::rgba(28, 30, 36, 245),
            border: ColorRgba::rgba(66, 72, 86, 220),
            text: ColorRgba::rgb(236, 240, 248),
            preedit_text: ColorRgba::rgb(138, 180, 248),
            comment_text: ColorRgba::rgb(142, 150, 168),
            highlight_bg: ColorRgba::rgb(52, 114, 232),
            highlight_text: ColorRgba::rgb(255, 255, 255),
            badge_bg: ColorRgba::rgb(46, 52, 64),
            badge_text: ColorRgba::rgb(174, 203, 250),
        }
    }

    pub fn fluent_light() -> Self {
        Self {
            id: "fluent_light".to_string(),
            name: "Fluent Light".to_string(),
            layout: CandidateLayout::Horizontal,
            show_preedit_in_popup: false,
            font_family: default_ui_font(),
            font_size: 16.0,
            preedit_font_size: 13.5,
            corner_radius: 10.0,
            item_radius: 6.0,
            padding_x: 12.0,
            padding_y: 9.0,
            item_gap: 10.0,
            background: ColorRgba::rgba(252, 253, 255, 248),
            border: ColorRgba::rgba(210, 216, 228, 240),
            text: ColorRgba::rgb(30, 34, 42),
            preedit_text: ColorRgba::rgb(22, 93, 216),
            comment_text: ColorRgba::rgb(120, 128, 144),
            highlight_bg: ColorRgba::rgb(26, 115, 232),
            highlight_text: ColorRgba::rgb(255, 255, 255),
            badge_bg: ColorRgba::rgb(234, 240, 250),
            badge_text: ColorRgba::rgb(22, 93, 216),
        }
    }

    pub fn tokyo_night() -> Self {
        Self {
            id: "tokyo_night".to_string(),
            name: "Tokyo Night".to_string(),
            layout: CandidateLayout::Horizontal,
            show_preedit_in_popup: false,
            font_family: default_ui_font(),
            font_size: 16.0,
            preedit_font_size: 13.5,
            corner_radius: 10.0,
            item_radius: 6.0,
            padding_x: 12.0,
            padding_y: 9.0,
            item_gap: 10.0,
            background: ColorRgba::rgba(26, 27, 38, 248),
            border: ColorRgba::rgba(65, 72, 104, 230),
            text: ColorRgba::rgb(192, 202, 245),
            preedit_text: ColorRgba::rgb(122, 162, 247),
            comment_text: ColorRgba::rgb(86, 95, 137),
            highlight_bg: ColorRgba::rgb(122, 162, 247),
            highlight_text: ColorRgba::rgb(26, 27, 38),
            badge_bg: ColorRgba::rgb(36, 40, 59),
            badge_text: ColorRgba::rgb(187, 154, 247),
        }
    }

    pub fn catppuccin_latte() -> Self {
        Self {
            id: "catppuccin_latte".to_string(),
            name: "Catppuccin Latte".to_string(),
            layout: CandidateLayout::Horizontal,
            show_preedit_in_popup: false,
            font_family: default_ui_font(),
            font_size: 16.0,
            preedit_font_size: 13.5,
            corner_radius: 10.0,
            item_radius: 6.0,
            padding_x: 12.0,
            padding_y: 9.0,
            item_gap: 10.0,
            background: ColorRgba::rgba(239, 241, 245, 248),
            border: ColorRgba::rgba(188, 192, 204, 240),
            text: ColorRgba::rgb(76, 79, 105),
            preedit_text: ColorRgba::rgb(30, 102, 245),
            comment_text: ColorRgba::rgb(124, 127, 147),
            highlight_bg: ColorRgba::rgb(136, 57, 239),
            highlight_text: ColorRgba::rgb(255, 255, 255),
            badge_bg: ColorRgba::rgb(220, 224, 232),
            badge_text: ColorRgba::rgb(136, 57, 239),
        }
    }
}
