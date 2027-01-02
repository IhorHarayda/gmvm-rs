//! Material Design 3 Dark tonal palettes, typography, shape tokens, and reusable M3 components.

use std::sync::atomic::{AtomicU8, Ordering};

use egui::{
    Color32, Context, CornerRadius, Frame, Margin, RichText, Shadow, Stroke, Style, Ui, Vec2,
    Visuals, WidgetText,
};
use serde::{Deserialize, Serialize};

/// Selectable Material Design 3 Dark color themes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    CrimsonRed,
    OceanBlue,
    EmeraldGreen,
    AmethystViolet,
    AmoledBlack,
}

impl ThemePreset {
    pub const ALL: [Self; 5] = [
        Self::CrimsonRed,
        Self::OceanBlue,
        Self::EmeraldGreen,
        Self::AmethystViolet,
        Self::AmoledBlack,
    ];

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::CrimsonRed => 0,
            Self::OceanBlue => 1,
            Self::EmeraldGreen => 2,
            Self::AmethystViolet => 3,
            Self::AmoledBlack => 4,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::OceanBlue,
            2 => Self::EmeraldGreen,
            3 => Self::AmethystViolet,
            4 => Self::AmoledBlack,
            _ => Self::CrimsonRed,
        }
    }

    pub const fn swatch(self) -> Color32 {
        match self {
            Self::CrimsonRed => Color32::from_rgb(0xE5, 0x39, 0x45),
            Self::OceanBlue => Color32::from_rgb(0x3B, 0x82, 0xF6),
            Self::EmeraldGreen => Color32::from_rgb(0x10, 0xB9, 0x81),
            Self::AmethystViolet => Color32::from_rgb(0x9C, 0x6B, 0xFF),
            Self::AmoledBlack => Color32::from_rgb(0x12, 0x12, 0x12),
        }
    }

    pub const fn palette(self) -> &'static M3Palette {
        match self {
            Self::CrimsonRed => &PALETTE_CRIMSON_RED,
            Self::OceanBlue => &PALETTE_OCEAN_BLUE,
            Self::EmeraldGreen => &PALETTE_EMERALD_GREEN,
            Self::AmethystViolet => &PALETTE_AMETHYST_VIOLET,
            Self::AmoledBlack => &PALETTE_AMOLED_BLACK,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct M3Palette {
    pub surface_dim: Color32,
    pub surface: Color32,
    pub surface_container_low: Color32,
    pub surface_container: Color32,
    pub surface_container_high: Color32,
    pub surface_container_highest: Color32,
    pub primary: Color32,
    pub on_primary: Color32,
    pub primary_container: Color32,
    pub on_primary_container: Color32,
    pub accent_crimson: Color32,
    pub secondary: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,
    pub tertiary: Color32,
    pub tertiary_container: Color32,
    pub on_surface: Color32,
    pub on_surface_variant: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    pub error: Color32,
    pub success: Color32,
}

const PALETTE_CRIMSON_RED: M3Palette = M3Palette {
    surface_dim: Color32::from_rgb(0x11, 0x0E, 0x0F),
    surface: Color32::from_rgb(0x16, 0x12, 0x13),
    surface_container_low: Color32::from_rgb(0x1E, 0x19, 0x1A),
    surface_container: Color32::from_rgb(0x23, 0x1D, 0x1F),
    surface_container_high: Color32::from_rgb(0x2E, 0x26, 0x28),
    surface_container_highest: Color32::from_rgb(0x3A, 0x30, 0x32),
    primary: Color32::from_rgb(0xFF, 0xB3, 0xB5),
    on_primary: Color32::from_rgb(0x68, 0x00, 0x16),
    primary_container: Color32::from_rgb(0x93, 0x00, 0x22),
    on_primary_container: Color32::from_rgb(0xFF, 0xDA, 0xDA),
    accent_crimson: Color32::from_rgb(0xE5, 0x39, 0x45),
    secondary: Color32::from_rgb(0xE6, 0xBD, 0xBD),
    secondary_container: Color32::from_rgb(0x5D, 0x3F, 0x40),
    on_secondary_container: Color32::from_rgb(0xFF, 0xDA, 0xDA),
    tertiary: Color32::from_rgb(0xE5, 0xC1, 0x8D),
    tertiary_container: Color32::from_rgb(0x5B, 0x43, 0x1A),
    on_surface: Color32::from_rgb(0xEF, 0xDF, 0xDF),
    on_surface_variant: Color32::from_rgb(0xC9, 0xB4, 0xB5),
    outline: Color32::from_rgb(0x9E, 0x8B, 0x8C),
    outline_variant: Color32::from_rgb(0x52, 0x43, 0x44),
    error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
    success: Color32::from_rgb(0x8D, 0xD8, 0xA4),
};

const PALETTE_OCEAN_BLUE: M3Palette = M3Palette {
    surface_dim: Color32::from_rgb(0x0D, 0x11, 0x17),
    surface: Color32::from_rgb(0x11, 0x16, 0x1E),
    surface_container_low: Color32::from_rgb(0x17, 0x1D, 0x27),
    surface_container: Color32::from_rgb(0x1C, 0x23, 0x30),
    surface_container_high: Color32::from_rgb(0x25, 0x2E, 0x3F),
    surface_container_highest: Color32::from_rgb(0x30, 0x3B, 0x4F),
    primary: Color32::from_rgb(0x9E, 0xC8, 0xFF),
    on_primary: Color32::from_rgb(0x00, 0x31, 0x5E),
    primary_container: Color32::from_rgb(0x00, 0x4A, 0x87),
    on_primary_container: Color32::from_rgb(0xD3, 0xE4, 0xFF),
    accent_crimson: Color32::from_rgb(0x2F, 0x7A, 0xF0),
    secondary: Color32::from_rgb(0xBB, 0xC7, 0xDB),
    secondary_container: Color32::from_rgb(0x3B, 0x48, 0x5B),
    on_secondary_container: Color32::from_rgb(0xD7, 0xE3, 0xF8),
    tertiary: Color32::from_rgb(0xD8, 0xBD, 0xE2),
    tertiary_container: Color32::from_rgb(0x52, 0x3F, 0x5C),
    on_surface: Color32::from_rgb(0xE1, 0xE6, 0xF0),
    on_surface_variant: Color32::from_rgb(0xB4, 0xBE, 0xCE),
    outline: Color32::from_rgb(0x88, 0x93, 0xA6),
    outline_variant: Color32::from_rgb(0x3F, 0x49, 0x59),
    error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
    success: Color32::from_rgb(0x8D, 0xD8, 0xA4),
};

const PALETTE_EMERALD_GREEN: M3Palette = M3Palette {
    surface_dim: Color32::from_rgb(0x0D, 0x13, 0x10),
    surface: Color32::from_rgb(0x11, 0x19, 0x15),
    surface_container_low: Color32::from_rgb(0x17, 0x21, 0x1C),
    surface_container: Color32::from_rgb(0x1C, 0x27, 0x22),
    surface_container_high: Color32::from_rgb(0x25, 0x33, 0x2C),
    surface_container_highest: Color32::from_rgb(0x30, 0x40, 0x38),
    primary: Color32::from_rgb(0x86, 0xE0, 0xAE),
    on_primary: Color32::from_rgb(0x00, 0x39, 0x21),
    primary_container: Color32::from_rgb(0x00, 0x52, 0x32),
    on_primary_container: Color32::from_rgb(0xB8, 0xF7, 0xD1),
    accent_crimson: Color32::from_rgb(0x16, 0xA3, 0x6A),
    secondary: Color32::from_rgb(0xB5, 0xCC, 0xBD),
    secondary_container: Color32::from_rgb(0x38, 0x4C, 0x40),
    on_secondary_container: Color32::from_rgb(0xD1, 0xE8, 0xD9),
    tertiary: Color32::from_rgb(0xA4, 0xCD, 0xDF),
    tertiary_container: Color32::from_rgb(0x24, 0x4C, 0x5B),
    on_surface: Color32::from_rgb(0xDF, 0xE8, 0xE2),
    on_surface_variant: Color32::from_rgb(0xB4, 0xC4, 0xBA),
    outline: Color32::from_rgb(0x86, 0x98, 0x8D),
    outline_variant: Color32::from_rgb(0x3E, 0x4E, 0x44),
    error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
    success: Color32::from_rgb(0x86, 0xE0, 0xAE),
};

const PALETTE_AMETHYST_VIOLET: M3Palette = M3Palette {
    surface_dim: Color32::from_rgb(0x11, 0x0E, 0x16),
    surface: Color32::from_rgb(0x16, 0x12, 0x1D),
    surface_container_low: Color32::from_rgb(0x1D, 0x18, 0x26),
    surface_container: Color32::from_rgb(0x22, 0x1D, 0x2D),
    surface_container_high: Color32::from_rgb(0x2D, 0x26, 0x3A),
    surface_container_highest: Color32::from_rgb(0x38, 0x30, 0x47),
    primary: Color32::from_rgb(0xD0, 0xBC, 0xFF),
    on_primary: Color32::from_rgb(0x38, 0x1E, 0x72),
    primary_container: Color32::from_rgb(0x4F, 0x37, 0x8B),
    on_primary_container: Color32::from_rgb(0xEA, 0xDD, 0xFF),
    accent_crimson: Color32::from_rgb(0x8E, 0x5E, 0xF5),
    secondary: Color32::from_rgb(0xCC, 0xC2, 0xDC),
    secondary_container: Color32::from_rgb(0x4A, 0x44, 0x58),
    on_secondary_container: Color32::from_rgb(0xE8, 0xDE, 0xF8),
    tertiary: Color32::from_rgb(0xEF, 0xB8, 0xC8),
    tertiary_container: Color32::from_rgb(0x63, 0x3B, 0x48),
    on_surface: Color32::from_rgb(0xE6, 0xE1, 0xEE),
    on_surface_variant: Color32::from_rgb(0xC6, 0xBE, 0xD2),
    outline: Color32::from_rgb(0x94, 0x8D, 0xA1),
    outline_variant: Color32::from_rgb(0x49, 0x43, 0x55),
    error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
    success: Color32::from_rgb(0x8D, 0xD8, 0xA4),
};

const PALETTE_AMOLED_BLACK: M3Palette = M3Palette {
    surface_dim: Color32::from_rgb(0x00, 0x00, 0x00),
    surface: Color32::from_rgb(0x00, 0x00, 0x00),
    surface_container_low: Color32::from_rgb(0x0A, 0x0A, 0x0B),
    surface_container: Color32::from_rgb(0x11, 0x11, 0x13),
    surface_container_high: Color32::from_rgb(0x1A, 0x1A, 0x1E),
    surface_container_highest: Color32::from_rgb(0x25, 0x25, 0x2A),
    primary: Color32::from_rgb(0xFF, 0x8A, 0x93),
    on_primary: Color32::from_rgb(0x5A, 0x00, 0x12),
    primary_container: Color32::from_rgb(0x88, 0x00, 0x1F),
    on_primary_container: Color32::from_rgb(0xFF, 0xDE, 0xE0),
    accent_crimson: Color32::from_rgb(0xE5, 0x39, 0x45),
    secondary: Color32::from_rgb(0xC8, 0xC8, 0xCE),
    secondary_container: Color32::from_rgb(0x2E, 0x2E, 0x34),
    on_secondary_container: Color32::from_rgb(0xEC, 0xEC, 0xF0),
    tertiary: Color32::from_rgb(0xE5, 0xC1, 0x8D),
    tertiary_container: Color32::from_rgb(0x4E, 0x3A, 0x16),
    on_surface: Color32::from_rgb(0xF2, 0xF2, 0xF5),
    on_surface_variant: Color32::from_rgb(0xA8, 0xA8, 0xB2),
    outline: Color32::from_rgb(0x78, 0x78, 0x82),
    outline_variant: Color32::from_rgb(0x2F, 0x2F, 0x36),
    error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
    success: Color32::from_rgb(0x8D, 0xD8, 0xA4),
};

static ACTIVE_THEME: AtomicU8 = AtomicU8::new(0);

#[inline]
pub fn active_theme() -> ThemePreset {
    ThemePreset::from_u8(ACTIVE_THEME.load(Ordering::Relaxed))
}

#[inline]
pub fn active_palette() -> &'static M3Palette {
    active_theme().palette()
}

/// Dynamic Material Design 3 color role accessors backed by the active [`ThemePreset`].
pub struct M3Colors;

impl M3Colors {
    #[inline]
    pub fn surface_dim() -> Color32 {
        active_palette().surface_dim
    }
    #[inline]
    pub fn surface() -> Color32 {
        active_palette().surface
    }
    #[inline]
    pub fn surface_container_low() -> Color32 {
        active_palette().surface_container_low
    }
    #[inline]
    pub fn surface_container() -> Color32 {
        active_palette().surface_container
    }
    #[inline]
    pub fn surface_container_high() -> Color32 {
        active_palette().surface_container_high
    }
    #[inline]
    pub fn surface_container_highest() -> Color32 {
        active_palette().surface_container_highest
    }
    #[inline]
    pub fn primary() -> Color32 {
        active_palette().primary
    }
    #[inline]
    pub fn on_primary() -> Color32 {
        active_palette().on_primary
    }
    #[inline]
    pub fn primary_container() -> Color32 {
        active_palette().primary_container
    }
    #[inline]
    pub fn on_primary_container() -> Color32 {
        active_palette().on_primary_container
    }
    #[inline]
    pub fn accent_crimson() -> Color32 {
        active_palette().accent_crimson
    }
    #[inline]
    pub fn secondary() -> Color32 {
        active_palette().secondary
    }
    #[inline]
    pub fn secondary_container() -> Color32 {
        active_palette().secondary_container
    }
    #[inline]
    pub fn on_secondary_container() -> Color32 {
        active_palette().on_secondary_container
    }
    #[inline]
    pub fn tertiary() -> Color32 {
        active_palette().tertiary
    }
    #[inline]
    pub fn tertiary_container() -> Color32 {
        active_palette().tertiary_container
    }
    #[inline]
    pub fn on_surface() -> Color32 {
        active_palette().on_surface
    }
    #[inline]
    pub fn on_surface_variant() -> Color32 {
        active_palette().on_surface_variant
    }
    #[inline]
    pub fn outline() -> Color32 {
        active_palette().outline
    }
    #[inline]
    pub fn outline_variant() -> Color32 {
        active_palette().outline_variant
    }
    #[inline]
    pub fn error() -> Color32 {
        active_palette().error
    }
    #[inline]
    pub fn success() -> Color32 {
        active_palette().success
    }
}

/// Apply the selected Material Design 3 Dark theme to an `egui::Context`.
pub fn apply_m3_theme(ctx: &Context, preset: ThemePreset) {
    ACTIVE_THEME.store(preset.to_u8(), Ordering::Relaxed);
    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = M3Colors::surface();
    visuals.window_fill = M3Colors::surface_container();
    visuals.extreme_bg_color = M3Colors::surface_dim();
    visuals.faint_bg_color = M3Colors::surface_container_low();
    visuals.code_bg_color = M3Colors::surface_dim();
    visuals.override_text_color = Some(M3Colors::on_surface());

    visuals.selection.bg_fill = M3Colors::primary_container();
    visuals.selection.stroke = Stroke::new(1.2_f32, M3Colors::primary());

    visuals.hyperlink_color = M3Colors::primary();
    visuals.warn_fg_color = M3Colors::tertiary();
    visuals.error_fg_color = M3Colors::error();

    visuals.window_corner_radius = CornerRadius::same(24);
    visuals.window_stroke = Stroke::new(1.0_f32, M3Colors::outline_variant());
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };

    visuals.widgets.noninteractive.bg_fill = M3Colors::surface_container();
    visuals.widgets.noninteractive.weak_bg_fill = M3Colors::surface_container_low();
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, M3Colors::outline_variant());
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, M3Colors::on_surface());
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);

    visuals.widgets.inactive.bg_fill = M3Colors::surface_container_high();
    visuals.widgets.inactive.weak_bg_fill = M3Colors::surface_container_high();
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, M3Colors::outline_variant());
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, M3Colors::on_surface());
    visuals.widgets.inactive.corner_radius = CornerRadius::same(12);

    visuals.widgets.hovered.bg_fill = M3Colors::surface_container_highest();
    visuals.widgets.hovered.weak_bg_fill = M3Colors::surface_container_highest();
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.2_f32, M3Colors::primary());
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, M3Colors::on_primary_container());
    visuals.widgets.hovered.corner_radius = CornerRadius::same(12);
    visuals.widgets.hovered.expansion = 0.5;

    visuals.widgets.active.bg_fill = M3Colors::primary_container();
    visuals.widgets.active.weak_bg_fill = M3Colors::primary_container();
    visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, M3Colors::primary());
    visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, M3Colors::on_primary_container());
    visuals.widgets.active.corner_radius = CornerRadius::same(12);

    visuals.widgets.open.bg_fill = M3Colors::surface_container_highest();
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, M3Colors::primary());
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, M3Colors::on_surface());
    visuals.widgets.open.corner_radius = CornerRadius::same(12);

    let mut style = Style {
        visuals,
        ..Style::default()
    };
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(16.0, 9.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.slider_width = 180.0;
    style.spacing.combo_width = 180.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    style.animation_time = 0.18;
    ctx.set_style(style);
}

/// Material Design 3 Filled Card (`16dp` corners, `surfaceContainer` fill).
pub fn m3_card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(M3Colors::surface_container())
        .stroke(Stroke::new(1.0_f32, M3Colors::outline_variant()))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(16))
        .show(ui, add_contents)
        .inner
}

/// Material Design 3 Elevated / Highlighted Card (`surfaceContainerHigh` fill).
pub fn m3_card_high<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(M3Colors::surface_container_high())
        .stroke(Stroke::new(1.0_f32, M3Colors::outline_variant()))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(14))
        .show(ui, add_contents)
        .inner
}

/// Material Design 3 Filled Primary Pill Button (full pill corners, crimson accent).
pub fn m3_filled_button(ui: &mut Ui, label: impl Into<WidgetText>) -> egui::Response {
    let enabled = ui.is_enabled();
    let (fill, fg) = if enabled {
        (M3Colors::accent_crimson(), M3Colors::on_primary_container())
    } else {
        (
            M3Colors::surface_container_highest(),
            M3Colors::on_surface_variant(),
        )
    };
    let text = match label.into() {
        WidgetText::RichText(rt) => (*rt).clone().color(fg).strong(),
        other => RichText::new(other.text()).color(fg).strong(),
    };
    ui.add(
        egui::Button::new(text)
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(255))
            .min_size(Vec2::new(0.0, 38.0)),
    )
}

/// Material Design 3 Filled Tonal Pill Button (`secondaryContainer` / `primaryContainer`).
pub fn m3_tonal_button(ui: &mut Ui, label: impl Into<WidgetText>) -> egui::Response {
    let text = match label.into() {
        WidgetText::RichText(rt) => (*rt).clone().color(M3Colors::on_secondary_container()),
        other => RichText::new(other.text()).color(M3Colors::on_secondary_container()),
    };
    ui.add(
        egui::Button::new(text)
            .fill(M3Colors::secondary_container())
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(255))
            .min_size(Vec2::new(0.0, 36.0)),
    )
}

/// Material Design 3 Outlined Pill Button.
pub fn m3_outlined_button(ui: &mut Ui, label: impl Into<WidgetText>) -> egui::Response {
    let text = match label.into() {
        WidgetText::RichText(rt) => (*rt).clone().color(M3Colors::primary()),
        other => RichText::new(other.text()).color(M3Colors::primary()),
    };
    ui.add(
        egui::Button::new(text)
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0_f32, M3Colors::outline()))
            .corner_radius(CornerRadius::same(255))
            .min_size(Vec2::new(0.0, 34.0)),
    )
}

/// Material Design 3 Filter / Segmented Pill Chip.
pub fn m3_chip(ui: &mut Ui, selected: bool, label: &str) -> egui::Response {
    let (fill, text_color, stroke) = if selected {
        (
            M3Colors::primary_container(),
            M3Colors::on_primary_container(),
            Stroke::new(1.0_f32, M3Colors::primary()),
        )
    } else {
        (
            M3Colors::surface_container_high(),
            M3Colors::on_surface_variant(),
            Stroke::new(1.0_f32, M3Colors::outline_variant()),
        )
    };
    ui.add(
        egui::Button::new(RichText::new(label).color(text_color).size(13.0))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(255))
            .min_size(Vec2::new(0.0, 30.0)),
    )
}

/// Material Design 3 small status badge pill (e.g. `GMPK`, `DATA.WIN`, `ZIP`, `CH1-5`).
pub fn m3_badge(ui: &mut Ui, text: &str, fill: Color32, fg: Color32) {
    Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(fg).size(11.0).strong());
        });
}

/// Section title in M3 Title Medium style.
pub fn m3_section_title(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .size(16.0)
            .strong()
            .color(M3Colors::on_surface()),
    );
}

/// Material Design 3 single-line outlined text field (34px height, centered text, matches pill buttons).
pub fn m3_text_field(ui: &mut Ui, value: &mut String, width: f32) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .desired_width(width)
            .margin(Margin::symmetric(12, 8))
            .vertical_align(egui::Align::Center),
    )
}

/// Compact M3 filter chip for narrower surfaces (e.g. F1 overlay header tabs).
pub fn m3_chip_compact(ui: &mut Ui, selected: bool, label: &str) -> egui::Response {
    let (fill, text_color, stroke) = if selected {
        (
            M3Colors::primary_container(),
            M3Colors::on_primary_container(),
            Stroke::new(1.0_f32, M3Colors::primary()),
        )
    } else {
        (
            M3Colors::surface_container_high(),
            M3Colors::on_surface_variant(),
            Stroke::new(1.0_f32, M3Colors::outline_variant()),
        )
    };
    ui.add(
        egui::Button::new(RichText::new(label).color(text_color).size(12.5))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(255))
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

/// Material Design 3 circular 36×36 icon button (e.g. crisp `×` close button in overlay header).
pub fn m3_icon_close_button(ui: &mut Ui) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new("×")
                .size(19.0)
                .strong()
                .color(M3Colors::on_surface()),
        )
        .fill(M3Colors::surface_container_high())
        .stroke(Stroke::new(1.0_f32, M3Colors::outline_variant()))
        .corner_radius(CornerRadius::same(255))
        .min_size(Vec2::splat(36.0)),
    )
}

#[derive(Clone, Copy, Debug)]
struct SlidingPillState {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

/// Compact horizontal Material Design 3 tab strip with a smoothly gliding crimson indicator pill.
///
/// Each tab sizes tightly to its label width, and the active pill slides and morphs smoothly
/// between tabs just like the left navigation rail.
pub fn m3_sliding_tabs(
    ui: &mut Ui,
    id_salt: &str,
    selected_idx: usize,
    labels: &[&str],
    compact: bool,
) -> Option<usize> {
    use crate::motion::exp_approach;

    let state_id = ui.make_persistent_id(id_salt);
    let dt = ui.input(|i| i.stable_dt);
    let prev_pill: Option<SlidingPillState> = ui.ctx().data(|d| d.get_temp(state_id));

    let mut clicked_idx = None;
    let mut target_rect: Option<egui::Rect> = None;

    let font_size = if compact { 12.5 } else { 13.5 };
    let pad_x = if compact { 11.0 } else { 14.0 };
    let tab_h = if compact { 28.0 } else { 32.0 };

    let mut origin = egui::Pos2::ZERO;
    Frame::new()
        .fill(M3Colors::surface_container_low())
        .stroke(Stroke::new(1.0_f32, M3Colors::outline_variant()))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            origin = ui.cursor().min;
            // Paint the gliding crimson pill behind the tab labels (in container-local coords
            // so it moves cleanly with the sliding overlay sheet without lagging)
            if let Some(p) = prev_pill {
                let pill_rect = egui::Rect::from_min_max(
                    egui::pos2(origin.x + p.min_x, origin.y + p.min_y),
                    egui::pos2(origin.x + p.max_x, origin.y + p.max_y),
                );
                ui.painter().rect_filled(
                    pill_rect,
                    CornerRadius::same(255),
                    M3Colors::primary_container(),
                );
                ui.painter().rect_stroke(
                    pill_rect,
                    CornerRadius::same(255),
                    Stroke::new(1.0_f32, M3Colors::primary()),
                    egui::StrokeKind::Inside,
                );
            }

            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
                ui.spacing_mut().button_padding = Vec2::new(pad_x, 4.0);
                ui.horizontal_wrapped(|ui| {
                    for (idx, label) in labels.iter().enumerate() {
                        let is_selected = idx == selected_idx;
                        let fg = if is_selected {
                            M3Colors::on_primary_container()
                        } else {
                            M3Colors::on_surface_variant()
                        };
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(*label).size(font_size).color(fg).strong(),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(255))
                            .min_size(Vec2::new(0.0, tab_h)),
                        );
                        if is_selected {
                            target_rect = Some(egui::Rect::from_min_max(
                                egui::pos2(resp.rect.min.x - origin.x, resp.rect.min.y - origin.y),
                                egui::pos2(resp.rect.max.x - origin.x, resp.rect.max.y - origin.y),
                            ));
                        }
                        if resp.clicked() && !is_selected {
                            clicked_idx = Some(idx);
                        }
                    }
                });
            });
        });

    if let Some(rect) = target_rect {
        let next = match prev_pill {
            Some(cur) => {
                let min_x = exp_approach(cur.min_x, rect.min.x, 24.0, dt);
                let min_y = exp_approach(cur.min_y, rect.min.y, 24.0, dt);
                let max_x = exp_approach(cur.max_x, rect.max.x, 24.0, dt);
                let max_y = exp_approach(cur.max_y, rect.max.y, 24.0, dt);
                let still_moving = (min_x - rect.min.x).abs() > 0.3
                    || (max_x - rect.max.x).abs() > 0.3
                    || (min_y - rect.min.y).abs() > 0.3
                    || (max_y - rect.max.y).abs() > 0.3;
                if still_moving {
                    ui.ctx().request_repaint();
                    SlidingPillState {
                        min_x,
                        min_y,
                        max_x,
                        max_y,
                    }
                } else {
                    SlidingPillState {
                        min_x: rect.min.x,
                        min_y: rect.min.y,
                        max_x: rect.max.x,
                        max_y: rect.max.y,
                    }
                }
            }
            None => SlidingPillState {
                min_x: rect.min.x,
                min_y: rect.min.y,
                max_x: rect.max.x,
                max_y: rect.max.y,
            },
        };
        ui.ctx().data_mut(|d| d.insert_temp(state_id, next));
    }

    clicked_idx
}

/// Draw a Material Design 3 floating bottom snackbar that slides up smoothly and auto-dismisses.
pub fn draw_m3_snackbar(
    ctx: &Context,
    snackbar: &mut Option<crate::motion::ToastSnackbar>,
    dt: f32,
) {
    let Some(toast) = snackbar.as_mut() else {
        return;
    };
    if !toast.step(dt) {
        *snackbar = None;
        return;
    }
    ctx.request_repaint();

    let vis = toast.visibility();
    let slide_y = (1.0 - vis) * 64.0;
    let fill = if toast.is_error {
        Color32::from_rgb(0x5A, 0x1A, 0x1E)
    } else {
        M3Colors::surface_container_highest()
    };
    let stroke_col = if toast.is_error {
        M3Colors::error()
    } else {
        M3Colors::primary()
    };
    let fg = if toast.is_error {
        M3Colors::error()
    } else {
        M3Colors::on_surface()
    };

    egui::Area::new(egui::Id::new("m3_bottom_snackbar"))
        .order(egui::Order::Foreground)
        .constrain(false)
        .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -22.0 + slide_y))
        .interactable(false)
        .show(ctx, |ui| {
            ui.multiply_opacity(vis);
            Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, stroke_col))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(18, 10))
                .shadow(Shadow {
                    offset: [0, 6],
                    blur: 18,
                    spread: 0,
                    color: Color32::from_black_alpha(140),
                })
                .show(ui, |ui| {
                    ui.label(RichText::new(&toast.message).color(fg).size(13.5).strong());
                });
        });
}

/// Material Design 3 theme selector chip with a live color swatch dot.
pub fn m3_theme_chip(ui: &mut Ui, selected: bool, swatch: Color32, label: &str) -> egui::Response {
    let fill = if selected {
        M3Colors::primary_container()
    } else {
        M3Colors::surface_container_high()
    };
    let stroke = if selected {
        Stroke::new(1.3_f32, M3Colors::primary())
    } else {
        Stroke::new(1.0_f32, M3Colors::outline_variant())
    };
    let fg = if selected {
        M3Colors::on_primary_container()
    } else {
        M3Colors::on_surface_variant()
    };

    let desired = Vec2::new(0.0, 32.0);
    let resp = ui.add(
        egui::Button::new(
            RichText::new(format!("    {label}"))
                .size(13.0)
                .color(fg)
                .strong(),
        )
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(255))
        .min_size(desired),
    );
    let dot_center = egui::pos2(resp.rect.left() + 15.0, resp.rect.center().y);
    ui.painter().circle_filled(dot_center, 6.0, swatch);
    ui.painter().circle_stroke(
        dot_center,
        6.0,
        Stroke::new(1.0_f32, Color32::from_white_alpha(120)),
    );
    resp
}
