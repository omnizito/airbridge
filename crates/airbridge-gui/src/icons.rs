//! Embedded crisp vector SVG icons for AirBridge's Liquid Glass UI.

use iced::widget::svg;
use iced::{Color, Length};

pub const LOGO_SVG: &[u8] = include_bytes!("../../../assets/icons/airbridge.svg");

const ICON_HOME: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M5 13a7 7 0 1 1 14 0"/><path d="M8.5 13a3.5 3.5 0 1 1 7 0"/><circle cx="12" cy="13" r="1.2" fill="currentColor"/><path d="M12 16v5"/></svg>"#;

const ICON_TRANSFERS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M7 16V4m0 0-3 3m3-3 3 3"/><path d="M17 8v12m0 0 3-3m-3 3-3-3"/></svg>"#;

const ICON_DIAGNOSTICS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3 4 6v6c0 5 3.5 8.5 8 9 4.5-.5 8-4 8-9V6l-8-3z"/><path d="M9 12l2 2 4-4"/></svg>"#;

const ICON_QR: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><path d="M14 14h3v3h-3zM20 14v3M14 20h6"/></svg>"#;

const ICON_SETTINGS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09c-.66 0-1.25.4-1.51 1z"/></svg>"#;

const ICON_PHONE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="2.5" width="12" height="19" rx="2.8"/><path d="M10.5 5.5h3"/><circle cx="12" cy="18.2" r="0.8" fill="currentColor"/></svg>"#;

const ICON_SEND: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M22 2 11 13"/><path d="M22 2 15 22l-4-9-9-4 20-7z"/></svg>"#;

const ICON_FOLDER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/></svg>"#;

pub fn logo(size: f32) -> svg::Svg<'static> {
    svg(svg::Handle::from_memory(LOGO_SVG))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
}

fn tinted_icon(bytes: &'static [u8], size: f32, color: Color) -> svg::Svg<'static> {
    svg(svg::Handle::from_memory(bytes))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_, _| svg::Style { color: Some(color) })
}

pub fn home(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_HOME, size, color)
}

pub fn transfers(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_TRANSFERS, size, color)
}

pub fn diagnostics(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_DIAGNOSTICS, size, color)
}

pub fn qr(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_QR, size, color)
}

pub fn settings(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_SETTINGS, size, color)
}

pub fn phone(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_PHONE, size, color)
}

pub fn send(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_SEND, size, color)
}

pub fn folder(size: f32, color: Color) -> svg::Svg<'static> {
    tinted_icon(ICON_FOLDER, size, color)
}
