//! Custom native Iced Canvas widgets:
//! - `RadarOrb`: Liquid Glass animated AirDrop discovery rings (only animates when active)
//! - `QrMatrix`: Crisp vector QR code rendered natively for Local Wi-Fi Fallback

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};

pub struct RadarOrb {
    pub active: bool,
    pub phase: f32,
    pub accent: Color,
    pub is_dark: bool,
}

impl<Message> canvas::Program<Message> for RadarOrb {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let center = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let max_r = bounds.width.min(bounds.height) * 0.46;

        // Subtle resting rings
        for frac in [0.42_f32, 0.70, 0.96] {
            let alpha = if self.active { 0.14 } else { 0.08 };
            let ring_color = if self.is_dark {
                Color::from_rgba(1.0, 1.0, 1.0, alpha)
            } else {
                Color::from_rgba(0.1, 0.2, 0.4, alpha)
            };
            frame.stroke(
                &Path::circle(center, max_r * frac),
                Stroke::default().with_color(ring_color).with_width(1.2),
            );
        }

        // Animated expanding Liquid Glass wave pulses when AirDrop is active
        if self.active {
            for i in 0..3 {
                let t = (self.phase + (i as f32) / 3.0) % 1.0;
                let r = max_r * (0.28 + 0.72 * t);
                let alpha = (1.0 - t).powf(1.5) * 0.55;
                let c = Color {
                    a: alpha,
                    ..self.accent
                };
                frame.stroke(
                    &Path::circle(center, r),
                    Stroke::default()
                        .with_color(c)
                        .with_width(2.0 + (1.0 - t) * 1.4),
                );
            }
        }

        // Soft ambient glow behind the core orb
        let glow_alpha = if self.active { 0.24 } else { 0.10 };
        frame.fill(
            &Path::circle(center, max_r * 0.38),
            Color {
                a: glow_alpha,
                ..self.accent
            },
        );

        // Glass core sphere
        let core_r = max_r * 0.27;
        let core_fill = if self.active {
            self.accent
        } else if self.is_dark {
            Color::from_rgba8(64, 78, 108, 0.80)
        } else {
            Color::from_rgba8(152, 168, 198, 0.80)
        };
        frame.fill(&Path::circle(center, core_r), core_fill);

        // Specular highlight arc on top of glass core
        let highlight_center = Point::new(center.x, center.y - core_r * 0.24);
        frame.fill(
            &Path::circle(highlight_center, core_r * 0.58),
            Color::from_rgba(1.0, 1.0, 1.0, if self.active { 0.22 } else { 0.15 }),
        );

        // Crisp rim
        frame.stroke(
            &Path::circle(center, core_r),
            Stroke::default()
                .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.38))
                .with_width(1.2),
        );

        vec![frame.into_geometry()]
    }
}

pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl<Message> canvas::Program<Message> for QrMatrix {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        // Clean white quiet zone required by iPhone Camera QR scanner
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), Color::WHITE);

        if self.size == 0 || self.modules.len() != self.size * self.size {
            return vec![frame.into_geometry()];
        }

        let quiet = 2.0_f32;
        let total = self.size as f32 + quiet * 2.0;
        let cell = (bounds.width.min(bounds.height) / total).floor().max(1.0);
        let offset_x = (bounds.width - cell * self.size as f32) / 2.0;
        let offset_y = (bounds.height - cell * self.size as f32) / 2.0;
        let ink = Color::from_rgb8(14, 18, 28);

        for y in 0..self.size {
            for x in 0..self.size {
                if self.modules[y * self.size + x] {
                    frame.fill_rectangle(
                        Point::new(offset_x + x as f32 * cell, offset_y + y as f32 * cell),
                        Size::new(cell, cell),
                        ink,
                    );
                }
            }
        }

        vec![frame.into_geometry()]
    }
}
