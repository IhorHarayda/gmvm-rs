//! RPCS3-grade Standalone Launcher window in Material Design 3 Dark Red.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use egui::{
    Align, Color32, Context, CornerRadius, Frame, Key, Layout, Margin, RichText, Stroke, TextEdit,
    Ui, Vec2, ViewportCommand,
};

use crate::i18n::{Strings, tr};
use crate::motion::{TabTransition, ToastSnackbar, exp_approach};
use crate::overscroll::stretch_scroll_area;
use crate::settings_panel::{HotkeysPanelState, ui_about_panel, ui_help_panel, ui_settings_panel};
use crate::state::{GameSourceKind, RecentGame, UiSettings, detect_game_source, launch_game};
use crate::theme::{
    M3Colors, ThemePreset, apply_m3_theme, draw_m3_snackbar, m3_badge, m3_card, m3_card_high,
    m3_filled_button, m3_outlined_button, m3_section_title, m3_tonal_button,
};
use crate::tools_panel::ToolsPanelState;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum NavSection {
    #[default]
    Library,
    Tools,
    Hotkeys,
    Settings,
    Help,
    About,
}

impl NavSection {
    const ALL: [Self; 6] = [
        Self::Library,
        Self::Tools,
        Self::Hotkeys,
        Self::Settings,
        Self::Help,
        Self::About,
    ];

    fn index(self) -> usize {
        match self {
            Self::Library => 0,
            Self::Tools => 1,
            Self::Hotkeys => 2,
            Self::Settings => 3,
            Self::Help => 4,
            Self::About => 5,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Library => "▶",
            Self::Tools => "⚙",
            Self::Hotkeys => "⌨",
            Self::Settings => "☰",
            Self::Help => "?",
            Self::About => "i",
        }
    }

    fn label<'a>(self, s: &'a Strings) -> &'a str {
        match self {
            Self::Library => s.nav_library,
            Self::Tools => s.nav_tools,
            Self::Hotkeys => s.nav_hotkeys,
            Self::Settings => s.nav_settings,
            Self::Help => s.nav_help,
            Self::About => s.nav_about,
        }
    }
}

pub struct LauncherApp {
    settings: UiSettings,
    nav: NavSection,
    nav_pill_y: f32,
    nav_item_ys: [f32; 6],
    nav_pill_ready: bool,
    tab_anim: TabTransition,
    running_game: Arc<Mutex<Option<String>>>,
    restore_window_flag: Arc<AtomicBool>,
    pending_launch_toast: Arc<Mutex<Option<(String, bool)>>>,
    pending_launch: Option<RecentGame>,
    search_query: String,
    tools: ToolsPanelState,
    hotkeys: HotkeysPanelState,
    toast: Option<ToastSnackbar>,
    applied_theme: Option<ThemePreset>,
}

impl LauncherApp {
    pub fn new(initial_target: Option<PathBuf>) -> Self {
        let mut settings = UiSettings::load_or_default();
        let mut toast = None;
        if let Some(path) = initial_target {
            match detect_game_source(&path) {
                Ok(game) => settings.record_recent(game),
                Err(e) => toast = Some(ToastSnackbar::new(e, true)),
            }
        }
        Self {
            settings,
            nav: NavSection::Library,
            nav_pill_y: 0.0,
            nav_item_ys: [0.0; 6],
            nav_pill_ready: false,
            tab_anim: TabTransition::default(),
            running_game: Arc::new(Mutex::new(None)),
            restore_window_flag: Arc::new(AtomicBool::new(false)),
            pending_launch_toast: Arc::new(Mutex::new(None)),
            pending_launch: None,
            search_query: String::new(),
            tools: ToolsPanelState::default(),
            hotkeys: HotkeysPanelState::default(),
            toast,
            applied_theme: None,
        }
    }

    fn handle_smart_open_path(&mut self, path: PathBuf, auto_launch: bool) {
        match detect_game_source(&path) {
            Ok(game) => {
                self.settings.record_recent(game.clone());
                if auto_launch {
                    self.pending_launch = Some(game);
                } else {
                    self.toast = Some(ToastSnackbar::new(format!("Added {}", game.title), false));
                }
            }
            Err(e) => self.toast = Some(ToastSnackbar::new(e, true)),
        }
    }

    fn pick_smart_file(&mut self) {
        if let Some(path) = crate::file_dialog::pick_file(
            "GameMaker / Archives",
            &["win", "unx", "ios", "droid", "gmpk", "zip"],
        ) {
            self.handle_smart_open_path(path, true);
        }
    }

    fn pick_smart_folder(&mut self) {
        if let Some(path) = crate::file_dialog::pick_folder() {
            self.handle_smart_open_path(path, true);
        }
    }

    fn ui_library(&mut self, ui: &mut Ui, s: &Strings) {
        let running_title = self.running_game.lock().ok().and_then(|g| g.clone());
        let is_running = running_title.is_some();
        if let Some(title) = running_title {
            m3_card(ui, |ui| {
                ui.horizontal(|ui| {
                    m3_badge(
                        ui,
                        "RUNNING",
                        M3Colors::accent_crimson(),
                        M3Colors::on_primary_container(),
                    );
                    ui.label(RichText::new(title).strong().size(14.0));
                });
            });
            ui.add_space(8.0);
        }

        // Hero Smart Open card
        m3_card_high(ui, |ui| {
            ui.add_enabled_ui(!is_running, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if m3_filled_button(
                        ui,
                        RichText::new(format!("  {}  ", s.open_game_btn)).size(14.5),
                    )
                    .clicked()
                    {
                        self.pick_smart_file();
                    }
                    if m3_tonal_button(ui, s.open_folder_btn).clicked() {
                        self.pick_smart_folder();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.search_query)
                                .hint_text(s.filter_placeholder)
                                .desired_width(210.0)
                                .margin(Margin::symmetric(12, 8))
                                .vertical_align(Align::Center),
                        );
                    });
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(s.smart_open_hint)
                        .size(12.5)
                        .color(M3Colors::on_surface_variant()),
                );
                ui.label(
                    RichText::new(s.drop_hint)
                        .size(12.0)
                        .color(M3Colors::outline()),
                );
            });
        });

        ui.add_space(12.0);
        m3_section_title(ui, s.recent_games);
        ui.add_space(4.0);

        let query = self.search_query.trim().to_ascii_lowercase();
        let games: Vec<RecentGame> = self
            .settings
            .recent_games
            .iter()
            .filter(|g| {
                query.is_empty()
                    || g.title.to_ascii_lowercase().contains(&query)
                    || g.path
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect();

        if games.is_empty() {
            m3_card(ui, |ui| {
                ui.add_space(14.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(s.no_recent_games)
                            .size(14.0)
                            .color(M3Colors::on_surface_variant()),
                    );
                });
                ui.add_space(14.0);
            });
        } else {
            let mut to_launch: Option<RecentGame> = None;
            let mut to_remove: Option<PathBuf> = None;

            for game in &games {
                m3_card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&game.title)
                                        .size(15.5)
                                        .strong()
                                        .color(M3Colors::on_surface()),
                                );
                                let (bfill, bfg) = match game.kind {
                                    GameSourceKind::Gmpk => (
                                        M3Colors::primary_container(),
                                        M3Colors::on_primary_container(),
                                    ),
                                    GameSourceKind::Zip => {
                                        (M3Colors::tertiary_container(), M3Colors::tertiary())
                                    }
                                    _ => (
                                        M3Colors::secondary_container(),
                                        M3Colors::on_secondary_container(),
                                    ),
                                };
                                m3_badge(ui, game.kind.badge(), bfill, bfg);
                            });
                            ui.label(
                                RichText::new(game.path.display().to_string())
                                    .size(12.0)
                                    .color(M3Colors::on_surface_variant()),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if m3_outlined_button(ui, s.remove_btn).clicked() {
                                to_remove = Some(game.path.clone());
                            }
                            if ui
                                .add_enabled_ui(!is_running, |ui| {
                                    m3_filled_button(ui, format!("▶ {}", s.launch_btn))
                                })
                                .inner
                                .clicked()
                            {
                                to_launch = Some(game.clone());
                            }
                        });
                    });
                });
                ui.add_space(6.0);
            }

            if let Some(path) = to_remove {
                self.settings.recent_games.retain(|g| g.path != path);
                self.settings.save();
            }
            if let Some(game) = to_launch {
                self.pending_launch = Some(game);
            }
        }
    }
}

impl LauncherApp {
    pub fn update_ui(&mut self, ctx: &Context) {
        if self.applied_theme != Some(self.settings.theme) {
            apply_m3_theme(ctx, self.settings.theme);
            self.applied_theme = Some(self.settings.theme);
        }

        if let Ok(mut t) = self.pending_launch_toast.lock()
            && let Some((msg, is_err)) = t.take()
        {
            self.toast = Some(ToastSnackbar::new(msg, is_err));
        }

        // Restore launcher window automatically when the running game exits
        if self.restore_window_flag.swap(false, Ordering::SeqCst) {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        // Process pending game launch on a background thread (keeps UI smooth during large .gmpk extraction)
        if let Some(game) = self.pending_launch.take() {
            let already_running = self.running_game.lock().ok().and_then(|g| g.clone());
            if let Some(active_title) = already_running {
                self.toast = Some(ToastSnackbar::new(
                    format!("Already running: {active_title}"),
                    true,
                ));
            } else {
                let is_gmpk = game.kind == GameSourceKind::Gmpk;
                if let Ok(mut guard) = self.running_game.lock() {
                    *guard = Some(if is_gmpk {
                        format!("Extracting {}...", game.title)
                    } else {
                        game.title.clone()
                    });
                }
                if is_gmpk {
                    self.toast = Some(ToastSnackbar::new(
                        format!("Extracting {}...", game.title),
                        false,
                    ));
                }
                let settings_owned = self.settings.clone();
                let running_ref = Arc::clone(&self.running_game);
                let toast_ref = Arc::clone(&self.pending_launch_toast);
                let restore_ref = Arc::clone(&self.restore_window_flag);
                let ctx_clone = ctx.clone();
                std::thread::spawn(move || match launch_game(&game, &settings_owned) {
                    Ok((mut child, msg)) => {
                        if let Ok(mut guard) = running_ref.lock() {
                            *guard = Some(game.title.clone());
                        }
                        if let Ok(mut t) = toast_ref.lock() {
                            *t = Some((msg, false));
                        }
                        ctx_clone.send_viewport_cmd(ViewportCommand::Minimized(true));
                        ctx_clone.send_viewport_cmd(ViewportCommand::Visible(false));
                        ctx_clone.request_repaint();
                        let _ = child.wait();
                        if let Ok(mut guard) = running_ref.lock() {
                            *guard = None;
                        }
                        restore_ref.store(true, Ordering::SeqCst);
                        ctx_clone.request_repaint();
                    }
                    Err(e) => {
                        if let Ok(mut guard) = running_ref.lock() {
                            *guard = None;
                        }
                        if let Ok(mut t) = toast_ref.lock() {
                            *t = Some((e, true));
                        }
                        ctx_clone.request_repaint();
                    }
                });
            }
        }

        // Handle drag-and-drop of game files / folders anywhere in the window
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for path in dropped {
            self.handle_smart_open_path(path, true);
        }
        let is_hovering_drop = ctx.input(|i| !i.raw.hovered_files.is_empty());

        if ctx.input(|i| i.key_pressed(Key::Escape)) && self.toast.is_some() {
            self.toast = None;
        }

        let s = tr(self.settings.lang);
        let dt = ctx.input(|i| i.stable_dt);
        if self.tab_anim.step(dt) {
            ctx.request_repaint();
        }
        if self.nav_pill_ready {
            let target_y = self.nav_item_ys[self.nav.index()];
            if (self.nav_pill_y - target_y).abs() > 0.25 {
                self.nav_pill_y = exp_approach(self.nav_pill_y, target_y, 20.0, dt);
                ctx.request_repaint();
            } else {
                self.nav_pill_y = target_y;
            }
        }

        // Left Material Design 3 Navigation Rail
        egui::SidePanel::left("m3_nav_rail")
            .resizable(false)
            .exact_width(184.0)
            .frame(
                Frame::new()
                    .fill(M3Colors::surface_container_low())
                    .stroke(Stroke::new(1.0_f32, M3Colors::outline_variant()))
                    .inner_margin(Margin::symmetric(12, 16)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(s.app_title)
                        .size(22.0)
                        .strong()
                        .color(M3Colors::primary()),
                );
                ui.label(
                    RichText::new(s.subtitle_stable)
                        .size(11.5)
                        .color(M3Colors::on_surface_variant()),
                );
                ui.add_space(18.0);

                // Animated M3 navigation indicator pill locked to real button rects
                let item_h = 42.0_f32;
                let old_spacing_y = ui.spacing().item_spacing.y;
                ui.spacing_mut().item_spacing.y = 6.0;

                let pill_y = if self.nav_pill_ready {
                    self.nav_pill_y
                } else {
                    ui.cursor().top() + self.nav.index() as f32 * (item_h + 6.0)
                };
                let pill_rect = egui::Rect::from_min_size(
                    egui::pos2(ui.max_rect().left(), pill_y),
                    Vec2::new(ui.available_width(), item_h),
                );
                ui.painter().rect_filled(
                    pill_rect,
                    CornerRadius::same(255),
                    M3Colors::primary_container(),
                );

                for section in NavSection::ALL {
                    let idx = section.index();
                    let selected = self.nav == section;
                    let text_color = if selected {
                        M3Colors::on_primary_container()
                    } else {
                        M3Colors::on_surface_variant()
                    };
                    let btn = egui::Button::new(
                        RichText::new(format!("  {}   {}", section.icon(), section.label(s)))
                            .size(14.0)
                            .color(text_color)
                            .strong(),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(255))
                    .min_size(Vec2::new(ui.available_width(), item_h));

                    let resp = ui.add(btn);
                    self.nav_item_ys[idx] = resp.rect.top();
                    if resp.clicked() && self.nav != section {
                        self.tab_anim.trigger(self.nav.index(), idx);
                        self.nav = section;
                        ctx.request_repaint();
                    }
                }
                if !self.nav_pill_ready {
                    self.nav_pill_y = self.nav_item_ys[self.nav.index()];
                    self.nav_pill_ready = true;
                }
                ui.spacing_mut().item_spacing.y = old_spacing_y;

                // Bottom quick language switch pill (EN / UK)
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    let lang_btn = format!("🌐 {}", self.settings.lang.display_name());
                    if m3_outlined_button(ui, lang_btn).clicked() {
                        self.settings.lang = self.settings.lang.toggle();
                        self.settings.save();
                    }
                });
            });

        // Main content surface
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(M3Colors::surface())
                    .inner_margin(Margin::symmetric(22, 18)),
            )
            .show(ctx, |ui| {
                let overscroll = self.settings.overscroll_enabled;
                let tab_alpha = self.tab_anim.opacity();
                stretch_scroll_area(
                    ui,
                    ("launcher_scroll", self.nav.index()),
                    overscroll,
                    |ui| {
                        ui.multiply_opacity(tab_alpha);
                        match self.nav {
                            NavSection::Library => self.ui_library(ui, s),
                            NavSection::Tools => self.tools.ui(ui, s),
                            NavSection::Hotkeys => self.hotkeys.ui(ui, s),
                            NavSection::Settings => ui_settings_panel(ui, &mut self.settings, s),
                            NavSection::Help => ui_help_panel(ui, s),
                            NavSection::About => ui_about_panel(ui, s),
                        }
                    },
                );
            });

        // Drag-and-drop highlight scrim
        if is_hovering_drop {
            let screen = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop_scrim"),
            ));
            painter.rect_filled(
                screen,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(0x14, 0x09, 0x0B, 210),
            );
            painter.rect_stroke(
                screen.shrink(18.0),
                CornerRadius::same(24),
                Stroke::new(2.5_f32, M3Colors::accent_crimson()),
                egui::StrokeKind::Inside,
            );
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                s.drop_active,
                egui::FontId::proportional(22.0),
                M3Colors::on_primary_container(),
            );
        }

        // Floating animated M3 snackbar at bottom center
        draw_m3_snackbar(ctx, &mut self.toast, dt);

        // Allow Ctrl+Q to close cleanly
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Q)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

#[cfg(not(target_os = "android"))]
impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx);
    }
}
