//! Native Rust tool tabs (Decompiler, Saves, Web Server, ZIP Pack, native GMPK v1)
//! running asynchronously on background threads with live progress and logs.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use egui::{ProgressBar, RichText, TextEdit, Ui};
use gmvm_decompiler::{DecompileOptions, TargetPlatform, decompile_file};
use gmvm_tools::gmpk::{DEFAULT_CHUNK_SIZE, GmpkCodecMode, GmpkStreamReader, pack_gmpk_archive};
use gmvm_tools::pack::pack_game_dir;
use gmvm_tools::saves::{
    OverwritePolicy, default_save_base_dir, list_game_folders, pc_dir_to_web_json, web_json_to_pc,
};
use gmvm_tools::serve::{ServeOptions, default_web_dir, serve};

use crate::i18n::Strings;
use crate::motion::TabTransition;
use crate::theme::{
    M3Colors, m3_card, m3_chip, m3_filled_button, m3_outlined_button, m3_section_title,
    m3_sliding_tabs, m3_text_field, m3_tonal_button,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolTab {
    #[default]
    Gmpk,
    Decompiler,
    Saves,
    Serve,
    PackZip,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GmpkMode {
    #[default]
    Pack,
    Inspect,
    Verify,
    Extract,
}

#[derive(Default)]
pub struct WorkerProgress {
    pub running: bool,
    pub fraction: f32,
    pub status: String,
    pub log: String,
}

pub struct ToolsPanelState {
    pub active_tab: ToolTab,
    tab_anim: TabTransition,
    pub progress: Arc<Mutex<WorkerProgress>>,
    pub cancel_flag: Arc<AtomicBool>,

    // Decompiler fields
    pub dec_input: String,
    pub dec_output: String,
    pub dec_target: usize, // 0 = universal, 1 = html5, 2 = linux
    pub dec_mus: String,
    pub dec_name: String,

    // Saves fields
    pub sav_to_web: bool,
    pub sav_input: String,
    pub sav_output: String,
    pub sav_game: String,
    pub sav_overwrite: bool,

    // Web server fields
    pub srv_game: String,
    pub srv_host: String,
    pub srv_port: String,
    pub srv_started: bool,

    // ZIP pack fields
    pub zip_input: String,
    pub zip_output: String,

    // Native GMPK fields
    pub gmpk_mode: GmpkMode,
    pub gmpk_input_dir: String,
    pub gmpk_archive_path: String,
    pub gmpk_extract_dir: String,
    pub gmpk_codec: usize, // 0 = Auto, 1 = Deflate, 2 = Store
    pub gmpk_chunk_kb: u32,
}

impl Default for ToolsPanelState {
    fn default() -> Self {
        Self {
            active_tab: ToolTab::Gmpk,
            tab_anim: TabTransition::default(),
            progress: Arc::new(Mutex::new(WorkerProgress::default())),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            dec_input: String::new(),
            dec_output: String::new(),
            dec_target: 0,
            dec_mus: String::new(),
            dec_name: String::new(),
            sav_to_web: false,
            sav_input: String::new(),
            sav_output: String::new(),
            sav_game: String::new(),
            sav_overwrite: false,
            srv_game: String::new(),
            srv_host: "0.0.0.0".to_string(),
            srv_port: "8080".to_string(),
            srv_started: false,
            zip_input: String::new(),
            zip_output: String::new(),
            gmpk_mode: GmpkMode::Pack,
            gmpk_input_dir: String::new(),
            gmpk_archive_path: String::new(),
            gmpk_extract_dir: String::new(),
            gmpk_codec: 0,
            gmpk_chunk_kb: DEFAULT_CHUNK_SIZE / 1024,
        }
    }
}

impl ToolsPanelState {
    fn append_log(prog: &Arc<Mutex<WorkerProgress>>, line: impl AsRef<str>) {
        if let Ok(mut guard) = prog.lock() {
            if !guard.log.is_empty() {
                guard.log.push('\n');
            }
            guard.log.push_str(line.as_ref());
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, s: &Strings) {
        // Tool selector compact sliding-pill tab bar
        let dt = ui.input(|i| i.stable_dt);
        if self.tab_anim.step(dt) {
            ui.ctx().request_repaint();
        }
        let tool_tabs = [
            ToolTab::Gmpk,
            ToolTab::Decompiler,
            ToolTab::Saves,
            ToolTab::Serve,
            ToolTab::PackZip,
        ];
        let tool_labels = [
            s.tool_gmpk,
            s.tool_decompiler,
            s.tool_saves,
            s.tool_serve,
            s.tool_pack_zip,
        ];
        if let Some(new_idx) = m3_sliding_tabs(
            ui,
            "tools_main_tabs",
            self.active_tab as usize,
            &tool_labels,
            false,
        ) {
            let next_tab = tool_tabs[new_idx];
            self.tab_anim.trigger(self.active_tab as usize, new_idx);
            self.active_tab = next_tab;
            ui.ctx().request_repaint();
        }

        ui.add_space(6.0);

        let running = self.progress.lock().map(|p| p.running).unwrap_or(false);

        let tab_alpha = self.tab_anim.opacity();
        m3_card(ui, |ui| {
            ui.multiply_opacity(tab_alpha);
            match self.active_tab {
                ToolTab::Gmpk => self.ui_gmpk(ui, s, running),
                ToolTab::Decompiler => self.ui_decompiler(ui, s, running),
                ToolTab::Saves => self.ui_saves(ui, s, running),
                ToolTab::Serve => self.ui_serve(ui, s),
                ToolTab::PackZip => self.ui_pack_zip(ui, s, running),
            }
        });

        // Live progress bar + log output
        let (is_running, frac, status, log_text) = self
            .progress
            .lock()
            .map(|p| (p.running, p.fraction, p.status.clone(), p.log.clone()))
            .unwrap_or_default();

        if is_running {
            ui.ctx().request_repaint();
            ui.add_space(8.0);
            m3_card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(if status.is_empty() {
                            s.working_label
                        } else {
                            &status
                        })
                        .color(M3Colors::primary()),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if m3_outlined_button(ui, s.cancel_btn).clicked() {
                            self.cancel_flag.store(true, Ordering::Relaxed);
                        }
                    });
                });
                ui.add(
                    ProgressBar::new(frac)
                        .show_percentage()
                        .fill(M3Colors::accent_crimson()),
                );
            });
        }

        if !log_text.is_empty() {
            ui.add_space(8.0);
            m3_card(ui, |ui| {
                ui.horizontal(|ui| {
                    m3_section_title(ui, s.output_log);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if m3_outlined_button(ui, s.clear_log).clicked()
                            && let Ok(mut guard) = self.progress.lock()
                        {
                            guard.log.clear();
                        }
                    });
                });
                ui.add_space(4.0);
                let mut display = log_text;
                ui.add(
                    TextEdit::multiline(&mut display)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY)
                        .code_editor()
                        .interactive(false),
                );
            });
        }
    }

    fn ui_gmpk(&mut self, ui: &mut Ui, s: &Strings, running: bool) {
        let gmpk_modes = [
            GmpkMode::Pack,
            GmpkMode::Inspect,
            GmpkMode::Verify,
            GmpkMode::Extract,
        ];
        let gmpk_labels = [
            s.gmpk_mode_pack,
            s.gmpk_mode_inspect,
            s.gmpk_mode_verify,
            s.gmpk_mode_extract,
        ];
        if let Some(new_idx) = m3_sliding_tabs(
            ui,
            "gmpk_mode_tabs",
            self.gmpk_mode as usize,
            &gmpk_labels,
            true,
        ) {
            self.gmpk_mode = gmpk_modes[new_idx];
        }
        ui.add_space(8.0);

        match self.gmpk_mode {
            GmpkMode::Pack => {
                path_row(
                    ui,
                    s.gmpk_input_dir,
                    &mut self.gmpk_input_dir,
                    s.browse_btn,
                    true,
                    false,
                    &[],
                );
                path_row(
                    ui,
                    s.gmpk_archive_path,
                    &mut self.gmpk_archive_path,
                    s.browse_btn,
                    false,
                    true,
                    &["gmpk"],
                );
                ui.horizontal(|ui| {
                    ui.label(s.gmpk_codec_label);
                    for (idx, name) in [(0, "Auto"), (1, "Deflate"), (2, "Store")] {
                        if m3_chip(ui, self.gmpk_codec == idx, name).clicked() {
                            self.gmpk_codec = idx;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(s.gmpk_chunk_label);
                    for kb in [16u32, 32, 64, 128] {
                        let lbl = format!("{kb} KiB");
                        if m3_chip(ui, self.gmpk_chunk_kb == kb, &lbl).clicked() {
                            self.gmpk_chunk_kb = kb;
                        }
                    }
                });
            }
            GmpkMode::Inspect | GmpkMode::Verify => {
                path_row(
                    ui,
                    s.gmpk_archive_path,
                    &mut self.gmpk_archive_path,
                    s.browse_btn,
                    false,
                    false,
                    &["gmpk"],
                );
            }
            GmpkMode::Extract => {
                path_row(
                    ui,
                    s.gmpk_archive_path,
                    &mut self.gmpk_archive_path,
                    s.browse_btn,
                    false,
                    false,
                    &["gmpk"],
                );
                path_row(
                    ui,
                    s.gmpk_extract_dir,
                    &mut self.gmpk_extract_dir,
                    s.browse_btn,
                    true,
                    false,
                    &[],
                );
            }
        }

        ui.add_space(6.0);
        ui.add_enabled_ui(!running, |ui| {
            if m3_filled_button(ui, s.gmpk_start_btn).clicked() {
                self.start_gmpk_task();
            }
        });
    }

    fn start_gmpk_task(&mut self) {
        let mode = self.gmpk_mode;
        let in_dir = PathBuf::from(self.gmpk_input_dir.trim());
        let arch = PathBuf::from(self.gmpk_archive_path.trim());
        let out_dir = PathBuf::from(self.gmpk_extract_dir.trim());
        let codec = match self.gmpk_codec {
            1 => GmpkCodecMode::Deflate,
            2 => GmpkCodecMode::Store,
            _ => GmpkCodecMode::Auto,
        };
        let chunk_size = self.gmpk_chunk_kb.max(4) * 1024;
        let prog = Arc::clone(&self.progress);
        let cancel = Arc::clone(&self.cancel_flag);
        cancel.store(false, Ordering::Relaxed);
        if let Ok(mut g) = prog.lock() {
            g.running = true;
            g.fraction = 0.0;
            g.status = "GMPK...".to_string();
        }

        thread::spawn(move || {
            match mode {
                GmpkMode::Pack => {
                    let prog_cb = Arc::clone(&prog);
                    let res = pack_gmpk_archive(
                        &in_dir,
                        &arch,
                        codec,
                        chunk_size,
                        Some(move |done: u64, total: u64, rel: &str| {
                            if let Ok(mut g) = prog_cb.lock() {
                                g.fraction = (done as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                                g.status = format!("Packing {rel}");
                            }
                        }),
                        Some(&cancel),
                    );
                    match res {
                        Ok(r) => Self::append_log(
                            &prog,
                            format!(
                                "GMPK packed {} files ({} skipped) -> {}\nRaw: {:.2} MiB -> Packed: {:.2} MiB ({:.1}% saved, {} deduplicated chunks, {:.2}s)",
                                r.files_packed,
                                r.files_skipped,
                                r.output_path.display(),
                                r.raw_bytes as f64 / 1_048_576.0,
                                r.packed_bytes as f64 / 1_048_576.0,
                                r.saved_percent(),
                                r.dedup_chunks_saved,
                                r.elapsed_secs
                            ),
                        ),
                        Err(e) => Self::append_log(&prog, format!("GMPK error: {e}")),
                    }
                }
                GmpkMode::Inspect => {
                    match GmpkStreamReader::open(&arch, 16).and_then(|r| r.inspect()) {
                        Ok(info) => {
                            let mut msg = format!(
                                "GMPK v{} | {} files | {} unique chunks ({} refs) | chunk {} KiB\nRaw: {:.2} MiB | Packed: {:.2} MiB",
                                info.version,
                                info.entry_count,
                                info.unique_chunks,
                                info.total_chunk_refs,
                                info.chunk_size / 1024,
                                info.raw_bytes as f64 / 1_048_576.0,
                                info.packed_bytes as f64 / 1_048_576.0
                            );
                            for ent in info.entries.iter().take(25) {
                                msg.push_str(&format!(
                                    "\n  • {} ({:.1} KiB)",
                                    ent.path,
                                    ent.uncompressed_size as f64 / 1024.0
                                ));
                            }
                            if info.entries.len() > 25 {
                                msg.push_str(&format!("\n  ... +{} more", info.entries.len() - 25));
                            }
                            Self::append_log(&prog, msg);
                        }
                        Err(e) => Self::append_log(&prog, format!("Inspect error: {e}")),
                    }
                }
                GmpkMode::Verify => {
                    match GmpkStreamReader::open(&arch, 16).and_then(|mut r| r.verify()) {
                        Ok(v) => Self::append_log(
                            &prog,
                            format!(
                                "GMPK OK: verified {} files ({:.2} MiB) in {:.2}s",
                                v.files_verified,
                                v.bytes_verified as f64 / 1_048_576.0,
                                v.elapsed_secs
                            ),
                        ),
                        Err(e) => Self::append_log(&prog, format!("Verify FAILED: {e}")),
                    }
                }
                GmpkMode::Extract => match GmpkStreamReader::open(&arch, 16)
                    .and_then(|mut r| r.extract_all(&out_dir))
                {
                    Ok(count) => Self::append_log(
                        &prog,
                        format!("Extracted {count} files to {}", out_dir.display()),
                    ),
                    Err(e) => Self::append_log(&prog, format!("Extract error: {e}")),
                },
            }
            if let Ok(mut g) = prog.lock() {
                g.running = false;
                g.fraction = 1.0;
            }
        });
    }

    fn ui_decompiler(&mut self, ui: &mut Ui, s: &Strings, running: bool) {
        path_row(
            ui,
            s.dec_input_label,
            &mut self.dec_input,
            s.browse_btn,
            false,
            false,
            &["win", "unx", "ios", "droid"],
        );
        path_row(
            ui,
            s.dec_output_label,
            &mut self.dec_output,
            s.browse_btn,
            true,
            false,
            &[],
        );
        ui.horizontal(|ui| {
            ui.label(s.dec_target_label);
            for (idx, name) in [(0, "universal"), (1, "html5"), (2, "linux")] {
                if m3_chip(ui, self.dec_target == idx, name).clicked() {
                    self.dec_target = idx;
                }
            }
        });
        path_row(
            ui,
            s.dec_mus_label,
            &mut self.dec_mus,
            s.browse_btn,
            true,
            false,
            &[],
        );
        ui.horizontal(|ui| {
            ui.label(s.dec_name_label);
            m3_text_field(ui, &mut self.dec_name, 220.0);
        });
        ui.add_space(6.0);
        ui.add_enabled_ui(!running, |ui| {
            if m3_filled_button(ui, s.dec_start_btn).clicked() {
                let data_path = PathBuf::from(self.dec_input.trim());
                let out_dir = PathBuf::from(self.dec_output.trim());
                let target = match self.dec_target {
                    1 => TargetPlatform::Html5,
                    2 => TargetPlatform::Linux,
                    _ => TargetPlatform::Universal,
                };
                let mus_dir = if self.dec_mus.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(self.dec_mus.trim()))
                };
                let project_name = if self.dec_name.trim().is_empty() {
                    None
                } else {
                    Some(self.dec_name.trim().to_string())
                };
                let prog = Arc::clone(&self.progress);
                if let Ok(mut g) = prog.lock() {
                    g.running = true;
                    g.fraction = 0.2;
                    g.status = "Decompiling...".to_string();
                }
                thread::spawn(move || {
                    let opts = DecompileOptions {
                        output_dir: out_dir,
                        target,
                        mus_dir,
                        only_code: None,
                        project_name,
                    };
                    match decompile_file(&data_path, &opts) {
                        Ok(rep) => Self::append_log(
                            &prog,
                            format!(
                                "Decompiled {}/{} scripts ({} failed, {} lines) -> {}",
                                rep.decompiled_codes,
                                rep.total_codes,
                                rep.failed_codes,
                                rep.total_lines,
                                rep.output_dir.display()
                            ),
                        ),
                        Err(e) => Self::append_log(&prog, format!("Decompile error: {e}")),
                    }
                    if let Ok(mut g) = prog.lock() {
                        g.running = false;
                        g.fraction = 1.0;
                    }
                });
            }
        });
    }

    fn ui_saves(&mut self, ui: &mut Ui, s: &Strings, running: bool) {
        ui.horizontal(|ui| {
            ui.label(s.sav_mode_label);
            if m3_chip(ui, !self.sav_to_web, s.sav_mode_to_pc).clicked() {
                self.sav_to_web = false;
            }
            if m3_chip(ui, self.sav_to_web, s.sav_mode_to_web).clicked() {
                self.sav_to_web = true;
            }
        });
        path_row(
            ui,
            s.sav_input_label,
            &mut self.sav_input,
            s.browse_btn,
            self.sav_to_web,
            false,
            &["json"],
        );
        path_row(
            ui,
            s.sav_output_label,
            &mut self.sav_output,
            s.browse_btn,
            !self.sav_to_web,
            self.sav_to_web,
            &["json"],
        );
        ui.horizontal(|ui| {
            ui.label(s.sav_game_label);
            m3_text_field(ui, &mut self.sav_game, 200.0);
        });
        if !self.sav_to_web {
            ui.horizontal(|ui| {
                ui.label(s.sav_policy_label);
                if m3_chip(ui, !self.sav_overwrite, s.sav_policy_skip).clicked() {
                    self.sav_overwrite = false;
                }
                if m3_chip(ui, self.sav_overwrite, s.sav_policy_overwrite).clicked() {
                    self.sav_overwrite = true;
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running, |ui| {
                if m3_filled_button(ui, s.sav_convert_btn).clicked() {
                    let to_web = self.sav_to_web;
                    let input = PathBuf::from(self.sav_input.trim());
                    let output = PathBuf::from(self.sav_output.trim());
                    let game = if self.sav_game.trim().is_empty() {
                        None
                    } else {
                        Some(self.sav_game.trim().to_string())
                    };
                    let policy = if self.sav_overwrite {
                        OverwritePolicy::ReplaceAll
                    } else {
                        OverwritePolicy::SkipAll
                    };
                    let prog = Arc::clone(&self.progress);
                    if let Ok(mut g) = prog.lock() {
                        g.running = true;
                        g.fraction = 0.5;
                        g.status = "Converting saves...".to_string();
                    }
                    thread::spawn(move || {
                        let res = if to_web {
                            let src = if input.as_os_str().is_empty() {
                                default_save_base_dir()
                            } else {
                                Ok(input)
                            };
                            src.and_then(|src_dir| {
                                let out_json = if output.as_os_str().is_empty() {
                                    PathBuf::from("gmvm-saves-web.json")
                                } else {
                                    output
                                };
                                pc_dir_to_web_json(
                                    Some(&src_dir),
                                    Some(&out_json),
                                    game.as_deref(),
                                    policy,
                                )
                            })
                        } else {
                            let out_dir = if output.as_os_str().is_empty() {
                                default_save_base_dir()
                            } else {
                                Ok(output)
                            };
                            out_dir.and_then(|dir| {
                                web_json_to_pc(&input, Some(&dir), game.as_deref(), false, policy)
                            })
                        };
                        match res {
                            Ok(rep) => Self::append_log(
                                &prog,
                                format!(
                                    "Saves converted: {} written, {} skipped (games: {})",
                                    rep.written,
                                    rep.skipped,
                                    rep.games.join(", ")
                                ),
                            ),
                            Err(e) => Self::append_log(&prog, format!("Saves error: {e}")),
                        }
                        if let Ok(mut g) = prog.lock() {
                            g.running = false;
                            g.fraction = 1.0;
                        }
                    });
                }
            });
            if m3_tonal_button(ui, s.sav_list_btn).clicked() {
                match default_save_base_dir().and_then(|d| list_game_folders(&d)) {
                    Ok(list) => {
                        let lines = if list.is_empty() {
                            "No PC save folders found.".to_string()
                        } else {
                            list.into_iter()
                                .map(|(g, n)| format!("  • {g} ({n} files)"))
                                .collect::<Vec<_>>()
                                .join("\n")
                        };
                        Self::append_log(&self.progress, format!("PC Saves:\n{lines}"));
                    }
                    Err(e) => Self::append_log(&self.progress, format!("Saves list error: {e}")),
                }
            }
        });
    }

    fn ui_serve(&mut self, ui: &mut Ui, s: &Strings) {
        path_row(
            ui,
            s.srv_game_label,
            &mut self.srv_game,
            s.browse_btn,
            true,
            false,
            &[],
        );
        ui.horizontal(|ui| {
            ui.label(s.srv_host_label);
            m3_text_field(ui, &mut self.srv_host, 130.0);
            ui.label(s.srv_port_label);
            m3_text_field(ui, &mut self.srv_port, 70.0);
        });
        ui.add_space(6.0);
        if self.srv_started {
            ui.label(RichText::new(s.srv_running).color(M3Colors::success()));
        } else if m3_filled_button(ui, s.srv_start_btn).clicked() {
            let host = self.srv_host.trim().to_string();
            let port: u16 = self.srv_port.trim().parse().unwrap_or(8080);
            let game_path = if self.srv_game.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(self.srv_game.trim()))
            };
            let prog = Arc::clone(&self.progress);
            self.srv_started = true;
            Self::append_log(
                &prog,
                format!("Starting Web Server on http://{host}:{port} ..."),
            );
            thread::spawn(move || {
                let opts = ServeOptions {
                    host,
                    port,
                    web_dir: default_web_dir(),
                    game_path,
                };
                if let Err(e) = serve(opts) {
                    Self::append_log(&prog, format!("Web Server stopped: {e}"));
                }
            });
        }
    }

    fn ui_pack_zip(&mut self, ui: &mut Ui, s: &Strings, running: bool) {
        path_row(
            ui,
            s.zip_input_label,
            &mut self.zip_input,
            s.browse_btn,
            true,
            false,
            &[],
        );
        path_row(
            ui,
            s.zip_output_label,
            &mut self.zip_output,
            s.browse_btn,
            false,
            true,
            &["zip"],
        );
        ui.add_space(6.0);
        ui.add_enabled_ui(!running, |ui| {
            if m3_filled_button(ui, s.zip_pack_btn).clicked() {
                let in_dir = PathBuf::from(self.zip_input.trim());
                let out_zip = PathBuf::from(self.zip_output.trim());
                let prog = Arc::clone(&self.progress);
                if let Ok(mut g) = prog.lock() {
                    g.running = true;
                    g.fraction = 0.3;
                    g.status = "Packing ZIP...".to_string();
                }
                thread::spawn(move || {
                    match pack_game_dir(&in_dir, &out_zip) {
                        Ok(rep) => Self::append_log(
                            &prog,
                            format!(
                                "Packed {} files ({} skipped, {:.2} MiB) -> {}",
                                rep.files_packed,
                                rep.files_skipped,
                                rep.total_bytes as f64 / 1_048_576.0,
                                rep.output_zip.display()
                            ),
                        ),
                        Err(e) => Self::append_log(&prog, format!("ZIP pack error: {e}")),
                    }
                    if let Ok(mut g) = prog.lock() {
                        g.running = false;
                        g.fraction = 1.0;
                    }
                });
            }
        });
    }
}

fn path_row(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    browse_label: &str,
    pick_folder: bool,
    save_dialog: bool,
    extensions: &[&str],
) {
    ui.label(
        RichText::new(label)
            .size(12.5)
            .color(M3Colors::on_surface_variant()),
    );
    ui.allocate_ui_with_layout(
        egui::Vec2::new(ui.available_width(), 36.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let avail = (ui.available_width() - 104.0).max(120.0);
            m3_text_field(ui, value, avail);
            if m3_outlined_button(ui, browse_label).clicked() {
                let picked = if pick_folder {
                    crate::file_dialog::pick_folder()
                } else if save_dialog {
                    crate::file_dialog::save_file("Archive", extensions)
                } else {
                    crate::file_dialog::pick_file("Supported", extensions)
                };
                if let Some(p) = picked {
                    *value = p.display().to_string();
                }
            }
        },
    );
}
