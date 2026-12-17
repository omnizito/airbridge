//! Apple Liquid Glass-inspired visual theme for Iced 0.14 on KDE Plasma 6 Wayland.
//!
//! Designed with:
//! - Translucent dark & light frosted glass surfaces (paired with KWin Wayland blur,
//!   and graceful translucent opacity when blur is unavailable)
//! - Crisp 1px top-light specular borders and soft diffused shadows
//! - Apple Blue (`#0A84FF` dark / `#007AFF` light) accent palette
//! - Clean visual hierarchy with generous spacing and zero clutter

use airbridge_core::ThemeMode;
use iced::widget::{button, container, progress_bar, rule, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    pub window_glass: Color,
    pub sidebar_glass: Color,
    pub surface: Color,
    pub surface_elevated: Color,
    pub surface_hover: Color,
    pub border_specular: Color,
    pub border_subtle: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_soft: Color,
    pub success: Color,
    pub success_soft: Color,
    pub warning: Color,
    pub warning_soft: Color,
    pub danger: Color,
    pub danger_soft: Color,
    pub shadow: Color,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                is_dark: true,
                // Semi-transparent slate so KWin blurs desktop behind it, yet legible without blur
                window_glass: Color::from_rgba8(14, 18, 28, 0.84),
                sidebar_glass: Color::from_rgba8(20, 25, 38, 0.72),
                surface: Color::from_rgba8(30, 37, 54, 0.62),
                surface_elevated: Color::from_rgba8(40, 49, 70, 0.74),
                surface_hover: Color::from_rgba8(54, 66, 94, 0.78),
                border_specular: Color::from_rgba8(255, 255, 255, 0.16),
                border_subtle: Color::from_rgba8(255, 255, 255, 0.08),
                text_primary: Color::from_rgb8(242, 246, 255),
                text_secondary: Color::from_rgb8(170, 182, 206),
                text_muted: Color::from_rgb8(118, 130, 156),
                accent: Color::from_rgb8(10, 132, 255),
                accent_hover: Color::from_rgb8(48, 152, 255),
                accent_soft: Color::from_rgba8(10, 132, 255, 0.20),
                success: Color::from_rgb8(48, 209, 88),
                success_soft: Color::from_rgba8(48, 209, 88, 0.16),
                warning: Color::from_rgb8(255, 159, 10),
                warning_soft: Color::from_rgba8(255, 159, 10, 0.16),
                danger: Color::from_rgb8(255, 69, 58),
                danger_soft: Color::from_rgba8(255, 69, 58, 0.16),
                shadow: Color::from_rgba8(0, 0, 0, 0.36),
            },
            ThemeMode::Light => Self {
                is_dark: false,
                window_glass: Color::from_rgba8(242, 246, 252, 0.86),
                sidebar_glass: Color::from_rgba8(232, 238, 248, 0.76),
                surface: Color::from_rgba8(255, 255, 255, 0.76),
                surface_elevated: Color::from_rgba8(255, 255, 255, 0.90),
                surface_hover: Color::from_rgba8(226, 236, 252, 0.85),
                border_specular: Color::from_rgba8(255, 255, 255, 0.90),
                border_subtle: Color::from_rgba8(18, 30, 56, 0.10),
                text_primary: Color::from_rgb8(18, 24, 38),
                text_secondary: Color::from_rgb8(74, 86, 112),
                text_muted: Color::from_rgb8(120, 132, 158),
                accent: Color::from_rgb8(0, 122, 255),
                accent_hover: Color::from_rgb8(0, 104, 224),
                accent_soft: Color::from_rgba8(0, 122, 255, 0.14),
                success: Color::from_rgb8(40, 180, 74),
                success_soft: Color::from_rgba8(40, 180, 74, 0.14),
                warning: Color::from_rgb8(214, 128, 0),
                warning_soft: Color::from_rgba8(255, 159, 10, 0.16),
                danger: Color::from_rgb8(220, 48, 38),
                danger_soft: Color::from_rgba8(255, 59, 48, 0.14),
                shadow: Color::from_rgba8(14, 24, 48, 0.10),
            },
        }
    }
}

pub fn iced_theme(mode: ThemeMode) -> Theme {
    match mode {
        ThemeMode::Dark => Theme::Dark,
        ThemeMode::Light => Theme::Light,
    }
}

pub fn window_shell(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.window_glass)),
        text_color: Some(p.text_primary),
        border: Border {
            color: p.border_specular,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    }
}

pub fn sidebar(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.sidebar_glass)),
        text_color: Some(p.text_primary),
        border: Border {
            color: p.border_subtle,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    }
}

pub fn glass_panel(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.surface)),
        text_color: Some(p.text_primary),
        border: Border {
            color: p.border_specular,
            width: 1.0,
            radius: 18.0.into(),
        },
        shadow: Shadow {
            color: p.shadow,
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        ..container::Style::default()
    }
}

pub fn glass_card_elevated(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(p.surface_elevated)),
        text_color: Some(p.text_primary),
        border: Border {
            color: p.border_specular,
            width: 1.0,
            radius: 16.0.into(),
        },
        shadow: Shadow {
            color: p.shadow,
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        ..container::Style::default()
    }
}

pub fn tinted_banner(
    bg: Color,
    border_color: Color,
    text: Color,
) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        text_color: Some(text),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    }
}

pub fn pill_badge(bg: Color, text: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        text_color: Some(text),
        border: Border {
            color: Color { a: 0.28, ..text },
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    }
}

pub fn primary_button(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => p.accent_hover,
            button::Status::Pressed => Color {
                a: 0.85,
                ..p.accent
            },
            button::Status::Disabled => Color {
                a: 0.35,
                ..p.accent
            },
            button::Status::Active => p.accent,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.24),
                width: 1.0,
                radius: 12.0.into(),
            },
            shadow: Shadow {
                color: Color {
                    a: 0.30,
                    ..p.accent
                },
                offset: Vector::new(0.0, 4.0),
                blur_radius: 14.0,
            },
            snap: true,
        }
    }
}

pub fn glass_button(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => p.surface_hover,
            button::Status::Pressed => p.surface,
            button::Status::Disabled => Color {
                a: 0.35,
                ..p.surface
            },
            button::Status::Active => p.surface_elevated,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: p.text_primary,
            border: Border {
                color: p.border_specular,
                width: 1.0,
                radius: 12.0.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn danger_button(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => p.danger,
            _ => p.danger_soft,
        };
        let fg = match status {
            button::Status::Hovered => Color::WHITE,
            _ => p.danger,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: Color {
                    a: 0.35,
                    ..p.danger
                },
                width: 1.0,
                radius: 12.0.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn success_button(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => Color::from_rgb8(58, 222, 98),
            _ => p.success,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.25),
                width: 1.0,
                radius: 12.0.into(),
            },
            shadow: Shadow {
                color: Color {
                    a: 0.25,
                    ..p.success
                },
                offset: Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
            snap: true,
        }
    }
}

pub fn nav_button(p: Palette, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if active {
            p.accent_soft
        } else {
            match status {
                button::Status::Hovered => p.surface_hover,
                _ => Color::TRANSPARENT,
            }
        };
        let fg = if active { p.accent } else { p.text_secondary };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: if active {
                    Color {
                        a: 0.35,
                        ..p.accent
                    }
                } else {
                    Color::TRANSPARENT
                },
                width: 1.0,
                radius: 12.0.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn glass_input(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let border_color = match status {
            text_input::Status::Focused { .. } => p.accent,
            text_input::Status::Hovered => p.border_specular,
            _ => p.border_subtle,
        };
        text_input::Style {
            background: Background::Color(p.surface_elevated),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 10.0.into(),
            },
            icon: p.text_muted,
            placeholder: p.text_muted,
            value: p.text_primary,
            selection: p.accent_soft,
        }
    }
}

pub fn glass_progress(p: Palette) -> impl Fn(&Theme) -> progress_bar::Style {
    move |_| progress_bar::Style {
        background: Background::Color(p.border_subtle),
        bar: Background::Color(p.accent),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
    }
}

pub fn subtle_rule(p: Palette) -> impl Fn(&Theme) -> rule::Style {
    move |_| rule::Style {
        color: p.border_subtle,
        radius: 1.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}
