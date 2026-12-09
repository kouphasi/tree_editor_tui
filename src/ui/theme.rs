use ratatui::style::Color;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub surface: Color,
    pub ink: Color,
    pub ink_secondary: Color,
    pub ink_muted: Color,
    pub placeholder: Color,
    pub rule: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub border_active: Color,
    pub border_inactive: Color,
    pub selection_bg: Color,
    pub active_tree_row_bg: Color,
    pub search_bg: Color,
    pub search_fg: Color,
    pub cursor_block_bg: Color,
    pub cursor_block_fg: Color,
    pub mode_normal_bg: Color,
    pub mode_insert_bg: Color,
    pub mode_visual_bg: Color,
    pub mode_command_bg: Color,
    pub toast_bg: Color,
    pub toast_fg: Color,
    pub warn_fg: Color,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                bg: Color::Rgb(13, 16, 21),
                surface: Color::Rgb(22, 26, 35),
                ink: Color::Rgb(232, 235, 242),
                ink_secondary: Color::Rgb(195, 200, 212),
                ink_muted: Color::Rgb(138, 145, 160),
                placeholder: Color::Rgb(89, 96, 113),
                rule: Color::Rgb(95, 102, 120),
                accent: Color::Rgb(110, 172, 255),
                on_accent: Color::Rgb(11, 13, 18),
                border_active: Color::Rgb(110, 172, 255),
                border_inactive: Color::Rgb(58, 65, 82),
                selection_bg: Color::Rgb(42, 68, 110),
                active_tree_row_bg: Color::Rgb(26, 35, 52),
                search_bg: Color::Rgb(210, 153, 34),
                search_fg: Color::Rgb(16, 19, 26),
                cursor_block_bg: Color::Rgb(110, 172, 255),
                cursor_block_fg: Color::Rgb(11, 13, 18),
                mode_normal_bg: Color::Rgb(110, 172, 255),
                mode_insert_bg: Color::Rgb(86, 204, 157),
                mode_visual_bg: Color::Rgb(199, 146, 234),
                mode_command_bg: Color::Rgb(240, 180, 90),
                toast_bg: Color::Rgb(86, 204, 157),
                toast_fg: Color::Rgb(11, 13, 18),
                warn_fg: Color::Rgb(245, 169, 127),
            },
            ThemeMode::Light => Self {
                bg: Color::Rgb(238, 240, 243),
                surface: Color::Rgb(248, 249, 251),
                ink: Color::Rgb(16, 19, 26),
                ink_secondary: Color::Rgb(52, 58, 70),
                ink_muted: Color::Rgb(90, 97, 112),
                placeholder: Color::Rgb(150, 154, 163),
                rule: Color::Rgb(138, 144, 160),
                accent: Color::Rgb(32, 108, 214),
                on_accent: Color::Rgb(255, 255, 255),
                border_active: Color::Rgb(32, 108, 214),
                border_inactive: Color::Rgb(195, 201, 212),
                selection_bg: Color::Rgb(203, 223, 252),
                active_tree_row_bg: Color::Rgb(224, 234, 248),
                search_bg: Color::Rgb(247, 209, 109),
                search_fg: Color::Rgb(16, 19, 26),
                cursor_block_bg: Color::Rgb(32, 108, 214),
                cursor_block_fg: Color::Rgb(255, 255, 255),
                mode_normal_bg: Color::Rgb(32, 108, 214),
                mode_insert_bg: Color::Rgb(24, 138, 94),
                mode_visual_bg: Color::Rgb(132, 74, 188),
                mode_command_bg: Color::Rgb(196, 118, 20),
                toast_bg: Color::Rgb(24, 138, 94),
                toast_fg: Color::Rgb(255, 255, 255),
                warn_fg: Color::Rgb(186, 78, 32),
            },
        }
    }
}
