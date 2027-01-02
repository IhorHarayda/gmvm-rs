//! Hotkeys, Settings (with EN/UK language switcher), Help, and About panels.

use egui::{RichText, Slider, Ui, Vec2};
use gmvm_core::hotkeys::HotkeyConfig;

use crate::i18n::{Lang, Strings};
use crate::state::UiSettings;
use crate::theme::{
    M3Colors, ThemePreset, m3_badge, m3_card, m3_chip, m3_filled_button, m3_outlined_button,
    m3_section_title, m3_text_field, m3_theme_chip,
};

pub struct HotkeysPanelState {
    pub config: HotkeyConfig,
    pub status_msg: Option<String>,
}

impl Default for HotkeysPanelState {
    fn default() -> Self {
        Self {
            config: HotkeyConfig::load_or_default(),
            status_msg: None,
        }
    }
}

impl HotkeysPanelState {
    pub fn ui(&mut self, ui: &mut Ui, s: &Strings) {
        m3_card(ui, |ui| {
            m3_section_title(ui, s.hotkeys_title);
            ui.label(
                RichText::new(s.hotkeys_hint)
                    .size(12.5)
                    .color(M3Colors::on_surface_variant()),
            );
            ui.add_space(8.0);

            egui::Grid::new("hotkeys_grid")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    hotkey_row(ui, s.hk_toggle_menu, &mut self.config.toggle_menu);
                    hotkey_row(ui, s.hk_pause, &mut self.config.pause);
                    hotkey_row(ui, s.hk_toggle_fps, &mut self.config.toggle_fps);
                    hotkey_row(ui, s.hk_toggle_mute, &mut self.config.toggle_mute);
                    hotkey_row(ui, s.hk_fullscreen, &mut self.config.toggle_fullscreen);
                    hotkey_row(ui, s.hk_screenshot, &mut self.config.screenshot);
                    hotkey_row(ui, s.hk_fast_forward, &mut self.config.fast_forward);
                });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if m3_filled_button(ui, s.hk_save_btn).clicked() {
                    let path = HotkeyConfig::config_path();
                    match self.config.save_to(&path) {
                        Ok(()) => self.status_msg = Some(s.hk_saved_toast.to_string()),
                        Err(e) => self.status_msg = Some(format!("Error: {e}")),
                    }
                }
                if m3_outlined_button(ui, s.hk_reset_btn).clicked() {
                    self.config = HotkeyConfig::default();
                    let _ = self.config.save_to(&HotkeyConfig::config_path());
                    self.status_msg = Some(s.hk_saved_toast.to_string());
                }
            });

            if let Some(msg) = &self.status_msg {
                ui.add_space(4.0);
                ui.label(RichText::new(msg).color(M3Colors::success()));
            }
        });
    }
}

fn hotkey_row(ui: &mut Ui, label: &str, value: &mut String) {
    ui.label(label);
    m3_text_field(ui, value, 132.0);
    ui.end_row();
}

pub fn ui_settings_panel(ui: &mut Ui, settings: &mut UiSettings, s: &Strings) {
    let mut changed = false;

    // Language card (English default, Ukrainian toggle)
    m3_card(ui, |ui| {
        m3_section_title(ui, s.language_label);
        ui.label(
            RichText::new(s.language_desc)
                .size(12.5)
                .color(M3Colors::on_surface_variant()),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if m3_chip(ui, settings.lang == Lang::En, Lang::En.display_name()).clicked() {
                settings.lang = Lang::En;
                changed = true;
            }
            if m3_chip(ui, settings.lang == Lang::Uk, Lang::Uk.display_name()).clicked() {
                settings.lang = Lang::Uk;
                changed = true;
            }
        });
    });

    ui.add_space(10.0);

    // Default launch options
    m3_card(ui, |ui| {
        m3_section_title(ui, s.defaults_section);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(s.scale_label);
            for (val, lbl) in [
                (0u32, s.scale_auto),
                (1, "1×"),
                (2, "2×"),
                (3, "3×"),
                (4, "4×"),
            ] {
                if m3_chip(ui, settings.scale == val, lbl).clicked() {
                    settings.scale = val;
                    changed = true;
                }
            }
        });
        if ui
            .checkbox(&mut settings.fullscreen, s.fullscreen_label)
            .changed()
        {
            changed = true;
        }
        ui.horizontal(|ui| {
            ui.label(s.volume_label);
            if ui
                .add(
                    Slider::new(&mut settings.volume, 0.0..=1.0)
                        .custom_formatter(|v, _| format!("{}%", (v * 100.0).round() as i32)),
                )
                .changed()
            {
                changed = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label(s.extra_args_label);
            if m3_text_field(ui, &mut settings.extra_args, 220.0).changed() {
                changed = true;
            }
        });
    });

    ui.add_space(10.0);

    // UI & Motion card
    m3_card(ui, |ui| {
        m3_section_title(ui, s.ui_section);
        ui.add_space(6.0);
        ui.label(
            RichText::new(s.theme_label)
                .size(13.0)
                .color(M3Colors::on_surface_variant()),
        );
        ui.add_space(4.0);
        let theme_entries = [
            (ThemePreset::CrimsonRed, s.theme_crimson),
            (ThemePreset::OceanBlue, s.theme_ocean),
            (ThemePreset::EmeraldGreen, s.theme_emerald),
            (ThemePreset::AmethystViolet, s.theme_amethyst),
            (ThemePreset::AmoledBlack, s.theme_amoled),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            for (preset, label) in theme_entries {
                if m3_theme_chip(ui, settings.theme == preset, preset.swatch(), label).clicked()
                    && settings.theme != preset
                {
                    settings.theme = preset;
                    changed = true;
                }
            }
        });
        ui.add_space(10.0);
        if ui
            .checkbox(&mut settings.overscroll_enabled, s.overscroll_label)
            .changed()
        {
            changed = true;
        }
        ui.label(
            RichText::new(s.overscroll_desc)
                .size(12.5)
                .color(M3Colors::on_surface_variant()),
        );
    });

    if changed {
        settings.save();
    }
}

pub fn ui_help_panel(ui: &mut Ui, s: &Strings) {
    m3_card(ui, |ui| {
        m3_section_title(ui, s.help_title);
        ui.add_space(6.0);
        ui.label(
            RichText::new(s.help_body)
                .size(13.5)
                .color(M3Colors::on_surface()),
        );
    });
}

pub fn ui_about_panel(ui: &mut Ui, s: &Strings) {
    m3_card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(s.app_title)
                    .size(22.0)
                    .strong()
                    .color(M3Colors::primary()),
            );
            m3_badge(
                ui,
                "v27.1.1 STABLE",
                M3Colors::primary_container(),
                M3Colors::on_primary_container(),
            );
        });
        ui.add_space(8.0);
        ui.label(RichText::new(s.about_desc).size(14.0));
        ui.add_space(8.0);
        ui.label(
            RichText::new(s.about_compat)
                .size(13.0)
                .color(M3Colors::tertiary()),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(s.about_license)
                .size(12.5)
                .color(M3Colors::on_surface_variant()),
        );
    });
}
