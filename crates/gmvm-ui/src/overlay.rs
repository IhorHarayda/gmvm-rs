//! NVIDIA App-style right-docked Material Design 3 Modal Side Sheet for the `F1` in-game overlay.

use egui::{
    Align, Area, Color32, Context, CornerRadius, Frame, Id, Key, Layout, Margin, Order, RichText,
    Stroke, Vec2, ViewportCommand, pos2,
};

use crate::i18n::{Strings, tr};
use crate::motion::{SheetMotion, TabTransition, ToastSnackbar};
use crate::overscroll::stretch_scroll_area;
use crate::settings_panel::{HotkeysPanelState, ui_about_panel, ui_help_panel, ui_settings_panel};
use crate::state::{UiSettings, detect_game_source, launch_game};
use crate::theme::{
    M3Colors, ThemePreset, apply_m3_theme, draw_m3_snackbar, m3_badge, m3_card, m3_chip,
    m3_filled_button, m3_icon_close_button, m3_section_title, m3_sliding_tabs, m3_tonal_button,
};
use crate::tools_panel::ToolsPanelState;

#[derive(Clone, Debug, Default)]
pub struct OverlayLaunchInfo {
    pub game_title: String,
    pub room_name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OverlayTab {
    #[default]
    Game,
    Tools,
    Hotkeys,
    Settings,
    Help,
    About,
}

pub struct OverlayApp {
    pub(crate) info: OverlayLaunchInfo,
    pub(crate) settings: UiSettings,
    motion: SheetMotion,
    tab_anim: TabTransition,
    tab: OverlayTab,
    tools: ToolsPanelState,
    hotkeys: HotkeysPanelState,
    toast: Option<ToastSnackbar>,
    applied_theme: Option<ThemePreset>,
}

impl OverlayApp {
    pub fn new(info: OverlayLaunchInfo) -> Self {
        Self {
            info,
            settings: UiSettings::load_or_default(),
            motion: SheetMotion::default(),
            tab_anim: TabTransition::default(),
            tab: OverlayTab::Game,
            tools: ToolsPanelState::default(),
            hotkeys: HotkeysPanelState::default(),
            toast: None,
            applied_theme: None,
        }
    }

    pub(crate) fn request_close(&mut self) {
        self.motion.opening = false;
    }

    fn ui_game_tab(&mut self, ui: &mut egui::Ui, s: &Strings) {
        // Active session card
        if !self.info.game_title.is_empty() || !self.info.room_name.is_empty() {
            m3_card(ui, |ui| {
                ui.horizontal(|ui| {
                    m3_section_title(ui, s.active_session);
                    m3_badge(
                        ui,
                        "LIVE",
                        M3Colors::accent_crimson(),
                        M3Colors::on_primary_container(),
                    );
                });
                ui.add_space(4.0);
                if !self.info.game_title.is_empty() {
                    ui.label(
                        RichText::new(&self.info.game_title)
                            .size(15.0)
                            .strong()
                            .color(M3Colors::primary()),
                    );
                }
                if !self.info.room_name.is_empty() {
                    ui.label(
                        RichText::new(format!("{}: {}", s.current_room, self.info.room_name))
                            .size(12.5)
                            .color(M3Colors::on_surface_variant()),
                    );
                }
            });
            ui.add_space(10.0);
        }

        // Smart open another game/archive card
        m3_card(ui, |ui| {
            m3_section_title(ui, s.open_game_btn);
            ui.label(
                RichText::new(s.smart_open_hint)
                    .size(12.0)
                    .color(M3Colors::on_surface_variant()),
            );
            ui.add_space(8.0);
            let game_active = !self.info.game_title.trim().is_empty();
            ui.add_enabled_ui(!game_active, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if m3_filled_button(ui, s.open_game_btn).clicked()
                        && let Some(path) = crate::file_dialog::pick_file(
                            "GameMaker / Archives",
                            &["win", "unx", "ios", "droid", "gmpk", "zip"],
                        )
                    {
                        match detect_game_source(&path).and_then(|g| {
                            self.settings.record_recent(g.clone());
                            launch_game(&g, &self.settings)
                        }) {
                            Ok((_child, msg)) => self.toast = Some(ToastSnackbar::new(msg, false)),
                            Err(e) => self.toast = Some(ToastSnackbar::new(e, true)),
                        }
                    }
                    if m3_tonal_button(ui, s.open_folder_btn).clicked()
                        && let Some(path) = crate::file_dialog::pick_folder()
                    {
                        match detect_game_source(&path).and_then(|g| {
                            self.settings.record_recent(g.clone());
                            launch_game(&g, &self.settings)
                        }) {
                            Ok((_child, msg)) => self.toast = Some(ToastSnackbar::new(msg, false)),
                            Err(e) => self.toast = Some(ToastSnackbar::new(e, true)),
                        }
                    }
                });
            });
        });

        // Recent games quick list
        if !self.settings.recent_games.is_empty() {
            ui.add_space(10.0);
            m3_section_title(ui, s.recent_games);
            ui.add_space(4.0);
            let games = self.settings.recent_games.clone();
            for game in games.iter().take(8) {
                m3_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&game.title).strong().size(14.0));
                            ui.label(
                                RichText::new(game.kind.badge())
                                    .size(11.0)
                                    .color(M3Colors::primary()),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let game_active = !self.info.game_title.trim().is_empty();
                            if ui
                                .add_enabled_ui(!game_active, |ui| {
                                    m3_filled_button(ui, format!("▶ {}", s.launch_btn))
                                })
                                .inner
                                .clicked()
                            {
                                match launch_game(game, &self.settings) {
                                    Ok((_child, msg)) => {
                                        self.toast = Some(ToastSnackbar::new(msg, false))
                                    }
                                    Err(e) => self.toast = Some(ToastSnackbar::new(e, true)),
                                }
                            }
                        });
                    });
                });
                ui.add_space(6.0);
            }
        }
    }
}

impl OverlayApp {
    pub fn update_ui(&mut self, ctx: &Context) {
        if self.applied_theme != Some(self.settings.theme) {
            apply_m3_theme(ctx, self.settings.theme);
            self.applied_theme = Some(self.settings.theme);
        }

        let dt = ctx.input(|i| i.stable_dt);
        if self.motion.step(dt) {
            ctx.request_repaint();
        }
        if self.tab_anim.step(dt) {
            ctx.request_repaint();
        }
        if self.motion.is_closed() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        // Pressing Esc or F1 smoothly animates the side sheet back out
        if ctx.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::F1)) {
            self.request_close();
            ctx.request_repaint();
        }

        let s = tr(self.settings.lang);
        let t = self.motion.eased();
        let screen = ctx.screen_rect();
        let sheet_w = (screen.width() * 0.92).min(460.0);
        let slide_offset = (1.0 - t) * (sheet_w + 32.0);
        let sheet_x = screen.right() - sheet_w + slide_offset;

        // Subtle dim scrim on the left side; clicking scrim closes overlay smoothly
        let scrim_alpha = (t * 145.0).round() as u8;
        let scrim_rect = egui::Rect::from_min_max(screen.min, pos2(sheet_x, screen.bottom()));
        if scrim_rect.width() > 2.0 {
            let scrim_resp = Area::new(Id::new("m3_overlay_scrim"))
                .order(Order::Background)
                .constrain(false)
                .fixed_pos(scrim_rect.min)
                .show(ctx, |ui| {
                    let (rect, resp) =
                        ui.allocate_exact_size(scrim_rect.size(), egui::Sense::click());
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(0x0A, 0x06, 0x07, scrim_alpha),
                    );
                    resp
                })
                .inner;
            if scrim_resp.clicked() {
                self.request_close();
                ctx.request_repaint();
            }
        }

        // Right-docked Material Design 3 Modal Side Sheet (28dp rounded left corners)
        Area::new(Id::new("m3_right_side_sheet"))
            .order(Order::Middle)
            .constrain(false)
            .fixed_pos(pos2(sheet_x, screen.top()))
            .show(ctx, |ui| {
                let sheet_frame = Frame::new()
                    .fill(M3Colors::surface())
                    .stroke(Stroke::new(1.0_f32, M3Colors::outline_variant()))
                    .corner_radius(CornerRadius {
                        nw: 28,
                        sw: 28,
                        ne: 0,
                        se: 0,
                    })
                    .inner_margin(Margin::symmetric(18, 16));

                sheet_frame.show(ui, |ui| {
                    ui.set_min_size(Vec2::new(sheet_w - 36.0, screen.height() - 32.0));
                    ui.set_max_size(Vec2::new(sheet_w - 36.0, screen.height() - 32.0));

                    // Header bar
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(s.overlay_title)
                                    .size(19.0)
                                    .strong()
                                    .color(M3Colors::primary()),
                            );
                            ui.label(
                                RichText::new(s.subtitle_stable)
                                    .size(11.5)
                                    .color(M3Colors::on_surface_variant()),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if m3_icon_close_button(ui).clicked() {
                                self.request_close();
                                ctx.request_repaint();
                            }
                            let lang_code = self.settings.lang.code().to_uppercase();
                            if m3_chip(ui, false, &lang_code).clicked() {
                                self.settings.lang = self.settings.lang.toggle();
                                self.settings.save();
                            }
                        });
                    });

                    ui.add_space(10.0);

                    // Top M3 compact sliding-pill tab strip (glides smoothly like the side rail)
                    let ov_tabs = [
                        OverlayTab::Game,
                        OverlayTab::Tools,
                        OverlayTab::Hotkeys,
                        OverlayTab::Settings,
                        OverlayTab::Help,
                        OverlayTab::About,
                    ];
                    let ov_labels = [
                        s.nav_library,
                        s.nav_tools,
                        s.nav_hotkeys,
                        s.nav_settings,
                        s.nav_help,
                        s.nav_about,
                    ];
                    if let Some(new_idx) = m3_sliding_tabs(
                        ui,
                        "overlay_main_tabs",
                        self.tab as usize,
                        &ov_labels,
                        true,
                    ) {
                        let next_tab = ov_tabs[new_idx];
                        self.tab_anim.trigger(self.tab as usize, new_idx);
                        self.tab = next_tab;
                        ctx.request_repaint();
                    }

                    ui.add_space(10.0);

                    let overscroll = self.settings.overscroll_enabled;
                    let tab_alpha = self.tab_anim.opacity();
                    stretch_scroll_area(
                        ui,
                        ("overlay_scroll", self.tab as usize),
                        overscroll,
                        |ui| {
                            ui.multiply_opacity(tab_alpha);
                            match self.tab {
                                OverlayTab::Game => self.ui_game_tab(ui, s),
                                OverlayTab::Tools => self.tools.ui(ui, s),
                                OverlayTab::Hotkeys => self.hotkeys.ui(ui, s),
                                OverlayTab::Settings => {
                                    ui_settings_panel(ui, &mut self.settings, s)
                                }
                                OverlayTab::Help => ui_help_panel(ui, s),
                                OverlayTab::About => ui_about_panel(ui, s),
                            }
                        },
                    );
                });
            });

        draw_m3_snackbar(ctx, &mut self.toast, dt);
    }
}

#[cfg(not(target_os = "android"))]
impl eframe::App for OverlayApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Transparent framebuffer so the scrim + sliding right sheet float cleanly
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx);
    }
}
