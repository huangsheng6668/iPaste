//! Hairline Ledger 视觉令牌（严格对应 `design-system/ipaste/MASTER.md`）。

use gpui::{rgb, rgba, Rgba};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn from_pref(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("light") => ThemeMode::Light,
            Some("dark") => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }

    pub fn resolve(self, system_is_dark: bool) -> ThemeTokens {
        match self {
            ThemeMode::Light => ThemeTokens::light(),
            ThemeMode::Dark => ThemeTokens::dark(),
            ThemeMode::System => {
                if system_is_dark {
                    ThemeTokens::dark()
                } else {
                    ThemeTokens::light()
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemeTokens {
    pub is_dark: bool,
    pub bg_app: Rgba,
    pub surface: Rgba,
    pub surface_inset: Rgba,
    pub surface_hover: Rgba,
    pub row_selected: Rgba,
    pub border_hairline: Rgba,
    pub text_1: Rgba,
    pub text_2: Rgba,
    pub text_3: Rgba,
    pub text_faint: Rgba,
    pub accent: Rgba,
    pub accent_strong: Rgba,
    pub accent_fill: Rgba,
    pub on_accent_fill: Rgba,
    pub accent_soft: Rgba,
    pub danger: Rgba,
    pub danger_bg: Rgba,
}

impl ThemeTokens {
    pub fn light() -> Self {
        Self {
            is_dark: false,
            bg_app: rgb(0xf4f5f7),
            surface: rgb(0xffffff),
            surface_inset: rgb(0xf1f3f6),
            surface_hover: rgb(0xf6f7f9),
            row_selected: rgba(0x0d94881a),
            border_hairline: rgb(0xe4e6ec),
            text_1: rgb(0x17181c),
            text_2: rgb(0x5b5f70),
            text_3: rgb(0x666b7e),
            text_faint: rgb(0x9ba0b2),
            accent: rgb(0x0d9488),
            accent_strong: rgb(0x0f766e),
            accent_fill: rgb(0x0f766e),
            on_accent_fill: rgb(0xffffff),
            accent_soft: rgba(0x0d94881a),
            danger: rgb(0xc2410c),
            danger_bg: rgba(0xc2410c18),
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            bg_app: rgb(0x101114),
            surface: rgb(0x16181d),
            surface_inset: rgb(0x1e2128),
            surface_hover: rgb(0x21242c),
            row_selected: rgba(0x14b8a624),
            border_hairline: rgb(0x272a34),
            text_1: rgb(0xededef),
            text_2: rgb(0x9a9eb0),
            text_3: rgb(0x7d8296),
            text_faint: rgb(0x555a6d),
            accent: rgb(0x14b8a6),
            accent_strong: rgb(0x2dd4bf),
            accent_fill: rgb(0x14b8a6),
            on_accent_fill: rgb(0x0c0d10),
            accent_soft: rgba(0x14b8a624),
            danger: rgb(0xf97316),
            danger_bg: rgba(0xf9731622),
        }
    }
}

/// 几何刻度常量（`MASTER.md` §§ 2.5, 3）。
pub const PANEL_DEFAULT_WIDTH: f32 = 560.0;
pub const PANEL_SIDE_WIDTH: f32 = 720.0;
pub const PANEL_DEFAULT_HEIGHT: f32 = 620.0;
pub const PANEL_MIN_WIDTH: f32 = 420.0;
pub const PANEL_MIN_HEIGHT: f32 = 480.0;
pub const VIEWER_DEFAULT_WIDTH: f32 = 840.0;
pub const VIEWER_DEFAULT_HEIGHT: f32 = 620.0;
pub const SETTINGS_DEFAULT_WIDTH: f32 = 680.0;
pub const SETTINGS_DEFAULT_HEIGHT: f32 = 560.0;
pub const ROW_HEIGHT: f32 = 50.0;
pub const SPINE_WIDTH: f32 = 2.0;
pub const CARD_RADIUS: f32 = 8.0;
pub const CONTROL_RADIUS: f32 = 6.0;
