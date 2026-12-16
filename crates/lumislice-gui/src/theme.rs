use eframe::egui::{self, Color32, FontFamily, FontId, Response, Stroke, TextStyle, Vec2};

pub const BACKGROUND: Color32 = Color32::from_rgb(0x1E, 0x1F, 0x22);
pub const ACCENT: Color32 = Color32::from_rgb(0xC7, 0xA2, 0x4C);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(0x4A, 0x40, 0x30);
pub const PANEL_ALT: Color32 = Color32::from_rgb(0x38, 0x3B, 0x41);
pub const PANEL: Color32 = Color32::from_rgb(0x2B, 0x2D, 0x31);
pub const FIELD: Color32 = Color32::from_rgb(0x18, 0x19, 0x1C);
pub const BORDER: Color32 = Color32::from_rgb(0x4A, 0x4D, 0x54);
pub const PRIMARY_FILL: Color32 = Color32::from_rgb(0x4A, 0x40, 0x30);
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xE9, 0xEB);
pub const MUTED: Color32 = Color32::from_rgb(0xB8, 0xBB, 0xC2);
pub const DISABLED_TEXT: Color32 = Color32::from_rgb(0x9B, 0xA0, 0xA8);
pub const VIEWPORT: Color32 = BACKGROUND;

pub fn apply(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = FIELD;
    visuals.text_edit_bg_color = Some(FIELD);
    visuals.faint_bg_color = FIELD;
    visuals.code.bg_color = ACCENT_DARK;
    visuals.override_text_color = None;
    visuals.weak_text_color = Some(MUTED);
    visuals.disabled_alpha = 1.0;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT_DARK;
    visuals.selection.stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.bg_fill = PANEL;
    visuals.widgets.inactive.weak_bg_fill = PANEL;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = PANEL_ALT;
    visuals.widgets.hovered.weak_bg_fill = PANEL_ALT;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.bg_fill = ACCENT_DARK;
    visuals.widgets.active.weak_bg_fill = ACCENT_DARK;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.open.bg_fill = PANEL_ALT;
    visuals.widgets.open.weak_bg_fill = PANEL_ALT;
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.window_stroke = Stroke::new(1.0, BORDER);

    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.visuals = visuals;
    style.text_styles = [
        (
            TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(12.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(12.5, FontFamily::Proportional),
        ),
        (
            TextStyle::Heading,
            FontId::new(15.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.0, FontFamily::Monospace),
        ),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(8.0, 3.0);
    style.spacing.interact_size = egui::vec2(32.0, 24.0);
    style.spacing.indent = 12.0;
    ctx.set_style_of(egui::Theme::Dark, style);
}

pub fn secondary_button(
    ui: &mut egui::Ui,
    text: impl Into<egui::WidgetText>,
    enabled: bool,
    min_size: Option<Vec2>,
) -> Response {
    styled_button(ui, text, enabled, min_size, ButtonKind::Secondary)
}

pub fn selected_button(
    ui: &mut egui::Ui,
    text: impl Into<egui::WidgetText>,
    enabled: bool,
    min_size: Option<Vec2>,
) -> Response {
    styled_button(ui, text, enabled, min_size, ButtonKind::Selected)
}

pub fn primary_button(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    min_size: Option<Vec2>,
) -> Response {
    let text = if enabled {
        egui::RichText::new(text).color(TEXT).strong()
    } else {
        egui::RichText::new(text).color(DISABLED_TEXT)
    };
    styled_button(ui, text, enabled, min_size, ButtonKind::Primary)
}

#[derive(Clone, Copy)]
enum ButtonKind {
    Secondary,
    Selected,
    Primary,
}

fn styled_button(
    ui: &mut egui::Ui,
    text: impl Into<egui::WidgetText>,
    enabled: bool,
    min_size: Option<Vec2>,
    kind: ButtonKind,
) -> Response {
    ui.scope(|ui| {
        if !enabled {
            apply_disabled_button_style(ui.visuals_mut());
        } else {
            match kind {
                ButtonKind::Secondary => {}
                ButtonKind::Selected => apply_selected_button_style(ui.visuals_mut()),
                ButtonKind::Primary => apply_primary_button_style(ui.visuals_mut()),
            }
        }
        ui.add_enabled(
            enabled,
            egui::Button::new(text).min_size(min_size.unwrap_or(egui::vec2(0.0, 24.0))),
        )
    })
    .inner
}

fn apply_primary_button_style(visuals: &mut egui::Visuals) {
    for state in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        set_state(state, PRIMARY_FILL, TEXT, ACCENT);
    }
}

fn apply_selected_button_style(visuals: &mut egui::Visuals) {
    set_state(&mut visuals.widgets.inactive, ACCENT_DARK, TEXT, ACCENT);
}

fn apply_disabled_button_style(visuals: &mut egui::Visuals) {
    visuals.disabled_alpha = 1.0;
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, DISABLED_TEXT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
}

fn set_state(
    state: &mut egui::style::WidgetVisuals,
    background: Color32,
    foreground: Color32,
    border: Color32,
) {
    state.bg_fill = background;
    state.weak_bg_fill = background;
    state.fg_stroke = Stroke::new(1.0, foreground);
    state.bg_stroke = Stroke::new(1.0, border);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color32) -> f64 {
        fn linear(channel: u8) -> f64 {
            let value = f64::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
    }

    fn contrast(foreground: Color32, background: Color32) -> f64 {
        let foreground = luminance(foreground);
        let background = luminance(background);
        (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
    }

    fn assert_light_readable_text(
        name: &str,
        foreground: Color32,
        background: Color32,
        minimum_contrast: f64,
    ) {
        let lightness = luminance(foreground);
        let ratio = contrast(foreground, background);
        assert!(
            lightness >= 0.5,
            "{name} uses dark text: relative luminance {lightness:.3}"
        );
        assert!(
            ratio >= minimum_contrast,
            "{name} contrast {ratio:.2} is below {minimum_contrast}"
        );
    }

    #[test]
    fn key_color_pairs_meet_wcag_contrast_targets() {
        for background in [FIELD, PANEL, PANEL_ALT, BORDER, ACCENT_DARK, PRIMARY_FILL] {
            assert_light_readable_text("primary text", TEXT, background, 4.5);
        }
        assert!(contrast(DISABLED_TEXT, PANEL) >= 4.5);
        assert!(
            contrast(TEXT, ACCENT) < 4.5,
            "light text must not be placed directly on the amber accent"
        );
    }

    #[test]
    fn button_and_selected_chip_foregrounds_are_light_in_every_state() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let style = ctx.style_of(egui::Theme::Dark);
        let visuals = &style.visuals;
        for (name, state) in [
            ("inactive", visuals.widgets.inactive),
            ("hovered", visuals.widgets.hovered),
            ("active", visuals.widgets.active),
            ("open", visuals.widgets.open),
        ] {
            assert_eq!(state.fg_stroke.color, TEXT, "{name} button text");
            assert_light_readable_text(name, state.fg_stroke.color, state.bg_fill, 4.5);
        }
        assert_light_readable_text(
            "noninteractive",
            visuals.widgets.noninteractive.fg_stroke.color,
            visuals.widgets.noninteractive.bg_fill,
            4.5,
        );
        assert_eq!(visuals.selection.stroke.color, TEXT);
        assert_light_readable_text(
            "selected chip",
            visuals.selection.stroke.color,
            visuals.selection.bg_fill,
            4.5,
        );

        let mut primary = visuals.clone();
        apply_primary_button_style(&mut primary);
        for (name, state) in [
            ("primary inactive", primary.widgets.inactive),
            ("primary hovered", primary.widgets.hovered),
            ("primary active", primary.widgets.active),
            ("primary open", primary.widgets.open),
        ] {
            assert_eq!(state.fg_stroke.color, TEXT, "{name} text");
            assert_eq!(state.bg_fill, PRIMARY_FILL, "{name} fill");
            assert_eq!(state.bg_stroke.color, ACCENT, "{name} border");
            assert_light_readable_text(name, state.fg_stroke.color, state.bg_fill, 4.5);
        }

        let mut selected = visuals.clone();
        apply_selected_button_style(&mut selected);
        let state = selected.widgets.inactive;
        assert_eq!(state.fg_stroke.color, TEXT);
        assert_light_readable_text("selected button", state.fg_stroke.color, state.bg_fill, 4.5);

        let mut disabled = visuals.clone();
        apply_disabled_button_style(&mut disabled);
        assert_eq!(
            disabled.widgets.noninteractive.fg_stroke.color,
            DISABLED_TEXT
        );
        assert!(
            contrast(
                disabled.widgets.noninteractive.fg_stroke.color,
                disabled.widgets.noninteractive.bg_fill
            ) >= 4.5
        );
    }

    #[test]
    fn editor_controls_use_compact_metrics() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let style = ctx.style_of(egui::Theme::Dark);
        assert_eq!(style.spacing.item_spacing, egui::vec2(6.0, 4.0));
        assert_eq!(style.spacing.button_padding, egui::vec2(8.0, 3.0));
        assert_eq!(style.spacing.interact_size.y, 24.0);
        assert_eq!(style.text_styles[&TextStyle::Body].size, 12.5);
        assert_eq!(style.text_styles[&TextStyle::Button].size, 12.5);
    }
}
