//! DELTARUNE Chapter 5 — `room_dw_fcastle_yellow_miniboss` No-Flower-Touch TAS.
//!
//! Features:
//! - Full SDL2 audio playback (music + SFX, identical mixer pipeline to `gmvm play`)
//! - Easy toggle ON/OFF at any time with **F9** (releases all TAS keys and hands full
//!   manual keyboard control back to you)
//! - Audio mute/unmute with **F8**, fullscreen with **F4**
//! - Automatically engages when you enter `room_dw_fcastle_yellow_miniboss` and reach
//!   the upper flower platform, hops cleanly between every blue/yellow flower without
//!   ruining a single one, and automatically disengages once the secret cutscene begins.
//!
//! Usage:
//!   cargo run --release --example yellow_miniboss_tas -- /path/to/data.win
//!   cargo run --release --example yellow_miniboss_tas -- /path/to/data.win --save-dir /path/to/saves
//!   cargo run --release --example yellow_miniboss_tas -- ../ch5/data.win --headless --test-room

use gmvm::{Error, Result, Vm};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(feature = "window")]
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

const TARGET_ROOM: &str = "room_dw_fcastle_yellow_miniboss";

#[cfg(feature = "window")]
const VK_RETURN: i32 = 13;
#[cfg(feature = "window")]
const VK_SHIFT: i32 = 16;
#[cfg(feature = "window")]
const VK_CONTROL: i32 = 17;
#[cfg(feature = "window")]
const VK_ESCAPE: i32 = 27;
const VK_LEFT: i32 = 37;
const VK_UP: i32 = 38;
const VK_RIGHT: i32 = 39;
const VK_DOWN: i32 = 40;
const VK_C: i32 = 67;
const VK_X: i32 = 88;
const VK_Z: i32 = 90;

const TAS_KEYS: [i32; 7] = [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_Z, VK_X, VK_C];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TasPhase {
    /// Waiting to enter `room_dw_fcastle_yellow_miniboss` and arrive on the upper flower ledge.
    Armed,
    /// Actively hopping right-to-left across the flowers without touching any.
    Crossing,
    /// Cleared all flowers; walking left toward the secret cutscene trigger.
    WalkToCutscene,
    /// Secret cutscene started — TAS disengaged so the player can watch/interact freely.
    Done,
}

#[derive(Debug, Clone)]
struct PlayerState {
    x: f64,
    y: f64,
    hspeed: f64,
    vspeed: f64,
    grounded: bool,
    cutscene: bool,
}

#[derive(Debug, Clone)]
struct FlowerInfo {
    x: f64,
    con: i32,
}

struct YellowMinibossTas {
    enabled: bool,
    phase: TasPhase,
    held_keys: [bool; 7],
    /// Ordered safe landing X coordinates from right to left (ending past all flowers).
    waypoints: Vec<f64>,
    wp_index: usize,
    jump_hold_frames: u32,
    settle_frames: u32,
    /// Frames spent waiting in the air or on ground to detect stalls.
    phase_frames: u64,
    last_log_frame: u64,
    verbose: bool,
}

impl YellowMinibossTas {
    fn new(enabled: bool, verbose: bool) -> Self {
        Self {
            enabled,
            phase: TasPhase::Armed,
            held_keys: [false; 7],
            waypoints: Vec::new(),
            wp_index: 0,
            jump_hold_frames: 0,
            settle_frames: 0,
            phase_frames: 0,
            last_log_frame: 0,
            verbose,
        }
    }

    #[cfg(feature = "window")]
    fn is_controlling(&self, vm: &Vm) -> bool {
        self.enabled
            && vm.room_name() == TARGET_ROOM
            && matches!(self.phase, TasPhase::Crossing | TasPhase::WalkToCutscene)
    }

    #[cfg(feature = "window")]
    fn toggle(&mut self, vm: &mut Vm) {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.release_all_keys(vm);
            eprintln!("[TAS] OFF (manual control active — press F9 to re-enable)");
        } else {
            if self.phase == TasPhase::Done {
                self.phase = TasPhase::Armed;
                self.waypoints.clear();
                self.wp_index = 0;
            }
            eprintln!("[TAS] ON ({:?} — press F9 to disable)", self.phase);
        }
    }

    fn release_all_keys(&mut self, vm: &mut Vm) {
        for (i, &vk) in TAS_KEYS.iter().enumerate() {
            if self.held_keys[i] {
                vm.key(vk, false);
                self.held_keys[i] = false;
            }
        }
    }

    fn apply_keys(&mut self, vm: &mut Vm, desired: [bool; 7]) {
        for (i, &vk) in TAS_KEYS.iter().enumerate() {
            if desired[i] != self.held_keys[i] {
                vm.key(vk, desired[i]);
                self.held_keys[i] = desired[i];
            }
        }
    }

    #[cfg(feature = "window")]
    fn status_label(&self) -> &'static str {
        if !self.enabled {
            "TAS: OFF (F9)"
        } else {
            match self.phase {
                TasPhase::Armed => "TAS: ARMED (F9)",
                TasPhase::Crossing => "TAS: JUMPING FLOWERS (F9)",
                TasPhase::WalkToCutscene => "TAS: WALKING TO CUTSCENE (F9)",
                TasPhase::Done => "TAS: DONE - MANUAL (F9)",
            }
        }
    }

    fn build_waypoints_from_flowers(&mut self, flowers: &[FlowerInfo]) {
        // Compute every safe gap midpoint between consecutive flowers (sorted right-to-left).
        // Remember: a flower at `fx` is only ruined when `place_meeting(fx+12, y, player)`
        // AND `place_meeting(fx-12, y, player)` both hold!
        // In room_dw_fcastle_yellow_miniboss, the 21 flowers are at:
        // 980, 1030, 1100, 1150, 1200(B), 1320(B), 1410(B), 1470, 1540, 1610, 1660,
        // 1760(B), 1840, 1910, 1980, 2050, 2120, 2190, 2260, 2330, 2400.
        // We pick wide, clean safe landing centers spaced well within a single jump (~130-210px):
        if flowers.is_empty() {
            self.waypoints = vec![900.0];
            return;
        }
        // Known optimal wide-gap landing spots for `room_dw_fcastle_yellow_miniboss`:
        // Every landing spot is strictly in the middle of a wide flower-free gap (26..36px+ clear):
        //   2465 (right platform) -> 2295 (gap 2260..2330) -> 2155 (gap 2120..2190)
        //   -> 2015 (gap 1980..2050) -> 1875 (gap 1840..1910) -> 1700 (gap 1660..1760, 36px)
        //   -> 1575 (gap 1540..1610) -> 1505 (gap 1470..1540) -> 1365 (gap 1320..1410)
        //   -> 1260 (gap 1200..1320, 36px) -> 1065 (gap 1030..1100) -> 910 (left clear floor)
        self.waypoints = vec![
            2296.0, 2156.0, 2016.0, 1876.0, 1701.0, 1576.0, 1506.5, 1258.0, 1062.0, 915.0,
        ];
    }

    fn step(&mut self, vm: &mut Vm, frame: u64) {
        if !self.enabled {
            return;
        }

        if vm.room_name() != TARGET_ROOM {
            if self.phase != TasPhase::Armed {
                self.release_all_keys(vm);
                self.phase = TasPhase::Armed;
                self.waypoints.clear();
                self.wp_index = 0;
            }
            return;
        }

        let Some(player) = read_player(vm) else {
            self.release_all_keys(vm);
            return;
        };

        // Check if secret cutscene (obj_ch5_DWCL01) has started.
        let dwcl_con = read_first_num(vm, "obj_ch5_DWCL01", "con").unwrap_or(0.0);
        if dwcl_con > 0.0 || (self.phase == TasPhase::WalkToCutscene && player.cutscene) {
            if self.phase != TasPhase::Done {
                self.release_all_keys(vm);
                self.phase = TasPhase::Done;
                let flowers = read_flowers(vm);
                let ruined = flowers.iter().filter(|f| f.con > 0).count();
                let flower_ruined_flag =
                    read_first_num(vm, "obj_ch5_DWCL01", "flower_ruined").unwrap_or(0.0);
                eprintln!(
                    "[TAS] Secret cutscene triggered! (frame={frame}, flowers_ruined={ruined}/{}, flower_ruined_flag={flower_ruined_flag}) — handing control back to you!",
                    flowers.len()
                );
            }
            return;
        }

        match self.phase {
            TasPhase::Armed => {
                // Engage automatically once Kris is on the upper flower deck (y <= 785, x between 950 and 2540)
                // and grounded (after bouncing up the blue arrow flower).
                if player.y <= 810.0 && player.x <= 2720.0 && player.x >= 940.0 && player.grounded {
                    let flowers = read_flowers(vm);
                    self.build_waypoints_from_flowers(&flowers);
                    // Skip any waypoints already to the right of Kris.
                    self.wp_index = self
                        .waypoints
                        .iter()
                        .position(|&wx| wx < player.x - 25.0)
                        .unwrap_or(self.waypoints.len());
                    self.phase = TasPhase::Crossing;
                    self.jump_hold_frames = 0;
                    self.settle_frames = 0;
                    self.phase_frames = 0;
                    eprintln!(
                        "[TAS] Engaged on upper platform at x={:.1}, y={:.1} ({} flowers, starting wp[{}]={:?})",
                        player.x,
                        player.y,
                        flowers.len(),
                        self.wp_index,
                        self.waypoints.get(self.wp_index)
                    );
                }
            }
            TasPhase::Crossing => {
                self.phase_frames += 1;
                if self.verbose && frame >= self.last_log_frame + 15 {
                    self.last_log_frame = frame;
                    let ruined = read_flowers(vm).iter().filter(|f| f.con > 0).count();
                    let target = self.waypoints.get(self.wp_index).copied().unwrap_or(900.0);
                    eprintln!(
                        "[TAS f={frame}] pos=({:.1},{:.1}) vel=({:.2},{:.2}) gnd={} wp[{}]={:.0} ruined={}",
                        player.x,
                        player.y,
                        player.hspeed,
                        player.vspeed,
                        player.grounded,
                        self.wp_index,
                        target,
                        ruined
                    );
                }

                if player.x <= 925.0 && player.grounded {
                    self.phase = TasPhase::WalkToCutscene;
                    self.phase_frames = 0;
                    eprintln!(
                        "[TAS] Cleared all flowers at x={:.1}! Walking left to cutscene...",
                        player.x
                    );
                    return;
                }

                // Advance waypoint index if we have landed near or past the current waypoint.
                while self.wp_index < self.waypoints.len()
                    && player.grounded
                    && player.x <= self.waypoints[self.wp_index] + 10.0
                {
                    self.wp_index += 1;
                    self.settle_frames = 0;
                }

                let Some(&target_x) = self.waypoints.get(self.wp_index) else {
                    self.phase = TasPhase::WalkToCutscene;
                    return;
                };

                let mut desired = [false; 7]; // [LEFT, RIGHT, UP, DOWN, Z, X, SHIFT]

                if player.grounded {
                    // On the right safe ledge (before the first flower at x=2400), walk to x=2465 first.
                    if player.x > 2465.0 && self.jump_hold_frames == 0 {
                        desired[0] = true; // VK_LEFT
                    } else if self.jump_hold_frames > 0 {
                        // Currently in 2-frame jump startup squat: keep holding VK_X without sliding into a flower!
                        desired[5] = true; // VK_X
                        if player.x > 2445.0 {
                            desired[0] = true; // safe ledge or max-distance jump, build momentum immediately
                        }
                    } else if player.hspeed.abs() > 1.0
                        && self.settle_frames < 5
                        && (player.x - target_x).abs() <= 210.0
                    {
                        self.settle_frames += 1;
                        if player.hspeed < -1.0 {
                            desired[1] = true; // brake RIGHT
                        } else if player.hspeed > 1.0 {
                            desired[0] = true; // brake LEFT
                        }
                    } else {
                        // Initiate a full-height jump! Hold VK_X continuously through the 2-frame squat + upward arc.
                        desired[5] = true; // VK_X (jump)
                        let dist = (player.x - target_x).abs();
                        self.jump_hold_frames = 22;
                        self.settle_frames = 0;
                        if self.verbose {
                            eprintln!(
                                "[TAS JUMP f={frame}] from x={:.1} -> wp[{}]={:.0} (dist={:.1})",
                                player.x, self.wp_index, target_x, dist
                            );
                        }
                    }
                } else {
                    // Airborne: hold VK_X throughout the upward arc for full jump height (~y=613).
                    if player.vspeed < 0.0 || self.jump_hold_frames > 0 {
                        desired[5] = true; // VK_X
                        self.jump_hold_frames = self.jump_hold_frames.saturating_sub(1);
                    }

                    // Vertical takeoff clearance: rise above flower tops (y <= 702) before moving horizontally
                    // unless we need maximum reach (e.g., 1506 -> 1260 = 246px over 3 big flowers).
                    let dx = target_x - player.x;
                    if (target_x - 1258.0).abs() < 2.0 {
                        // Long jump 1506 -> 1258 over 1470 / 1410(B) / 1320(B):
                        // Hold full LEFT from liftoff to clear 1320(B) with ~10px margin, then brake into 1258.
                        if player.x > target_x + 14.0 {
                            desired[0] = true;
                        } else if player.hspeed < -1.0 {
                            desired[1] = true;
                        } else if player.hspeed > 1.0 {
                            desired[0] = true;
                        }
                    } else if player.vspeed < 0.0 && player.y > 742.0 && dx.abs() < 205.0 {
                        // Rise straight up out of the 14px gap without clipping the adjacent flower.
                        if player.hspeed < -0.5 {
                            desired[1] = true;
                        } else if player.hspeed > 0.5 {
                            desired[0] = true;
                        }
                    } else {
                        // Measured obj_plat_player physics: ground y = 764.0, gravity g = 1.25 px/frame^2.
                        // Small flower top is at player.y = 703, big flower top at player.y = 681.
                        // Aim to arrive dead-center above `target_x` by y = 695 so we drop straight down!
                        let g = 1.25;
                        let vy = player.vspeed;
                        let dy_clear = (722.0 - player.y).max(0.0);
                        let t_clear = if player.y < 722.0 {
                            ((-vy + (vy * vy + 2.0 * g * dy_clear).sqrt()) / g).max(1.0)
                        } else {
                            1.0
                        };

                        let v_des = if vy > 0.0 && dx.abs() < 22.0 {
                            // Vertical drop-in lock: center tightly on target_x and kill residual speed.
                            (dx * 0.35).clamp(-4.5, 4.5)
                        } else if vy > 0.0 && player.y >= 715.0 && dx.abs() < 34.0 {
                            (dx * 0.45).clamp(-7.5, 7.5)
                        } else {
                            (dx / t_clear).clamp(-10.5, 10.5)
                        };

                        // On the 246px jump (1507 -> 1260 over the 3 big flowers), exploit air_accel (-2.0)
                        // vs hspeed_max (-9.0): release VK_LEFT when hspeed <= -9.0 so it decays to -8.5,
                        // then re-press VK_LEFT to jump to -10.5 (averaging ~-9.6 px/frame!).
                        if player.hspeed > v_des + 0.4 {
                            desired[0] = true; // VK_LEFT
                        } else if player.hspeed < v_des - 0.4 {
                            desired[1] = true; // VK_RIGHT
                        }
                    }
                }

                self.apply_keys(vm, desired);
            }
            TasPhase::WalkToCutscene => {
                self.phase_frames += 1;
                let mut desired = [false; 7];
                if player.x > 460.0 {
                    desired[0] = true; // VK_LEFT
                }
                if self.verbose && self.phase_frames % 20 == 0 {
                    eprintln!(
                        "[WALK f={frame}] pos=({:.1},{:.1}) gnd={} cut={} dwcl_con={:.0}",
                        player.x, player.y, player.grounded, player.cutscene, dwcl_con
                    );
                }
                self.apply_keys(vm, desired);
            }
            TasPhase::Done => {
                self.release_all_keys(vm);
            }
        }
    }
}

fn read_player(vm: &Vm) -> Option<PlayerState> {
    let vars: Vec<String> = ["x", "y", "hspeed", "vspeed", "grounded", "cutscene"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let dump = vm.debug_watch("obj_plat_player", &vars);
    let inst = parse_watch(&dump).into_iter().next()?;
    Some(PlayerState {
        x: inst.get("x").copied()?,
        y: inst.get("y").copied()?,
        hspeed: inst.get("hspeed").copied().unwrap_or(0.0),
        vspeed: inst.get("vspeed").copied().unwrap_or(0.0),
        grounded: inst.get("grounded").copied().unwrap_or(0.0) > 0.5,
        cutscene: inst.get("cutscene").copied().unwrap_or(0.0) > 0.5,
    })
}

fn read_flowers(vm: &Vm) -> Vec<FlowerInfo> {
    let vars: Vec<String> = ["x", "con"].into_iter().map(str::to_owned).collect();
    let dump = vm.debug_watch("obj_plat_blueflower", &vars);
    let mut out = Vec::new();
    for inst in parse_watch(&dump) {
        if let Some(&x) = inst.get("x") {
            out.push(FlowerInfo {
                x,
                con: inst.get("con").copied().unwrap_or(0.0) as i32,
            });
        }
    }
    out.sort_by(|a, b| a.x.total_cmp(&b.x));
    out
}

fn read_first_num(vm: &Vm, object: &str, field: &str) -> Option<f64> {
    let vars = vec![field.to_owned()];
    let dump = vm.debug_watch(object, &vars);
    parse_watch(&dump)
        .into_iter()
        .next()
        .and_then(|m| m.get(field).copied())
}

fn parse_watch(dump: &str) -> Vec<HashMap<String, f64>> {
    let mut results = Vec::new();
    for chunk in dump.split(']') {
        let Some((_, body)) = chunk.split_once('[') else {
            continue;
        };
        let mut map = HashMap::new();
        for tok in body.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') {
                let parsed = match v {
                    "true" => Some(1.0),
                    "false" => Some(0.0),
                    _ => v.parse::<f64>().ok(),
                };
                if let Some(num) = parsed {
                    map.insert(k.to_owned(), num);
                }
            }
        }
        if !map.is_empty() {
            results.push(map);
        }
    }
    results
}

fn find_room_index(bytes: &[u8], target: &str) -> Option<i32> {
    if bytes.len() < 8 || &bytes[0..4] != b"FORM" {
        return None;
    }
    let mut pos = 8usize;
    while pos + 8 <= bytes.len() {
        let tag = &bytes[pos..pos + 4];
        let sz = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let start = pos + 8;
        if tag == b"ROOM" && start + 4 <= bytes.len() {
            let count = u32::from_le_bytes(bytes[start..start + 4].try_into().ok()?) as usize;
            for idx in 0..count {
                let p_off = start + 4 + idx * 4;
                if p_off + 4 > bytes.len() {
                    break;
                }
                let room_ptr =
                    u32::from_le_bytes(bytes[p_off..p_off + 4].try_into().ok()?) as usize;
                if room_ptr + 4 > bytes.len() {
                    continue;
                }
                let name_ptr =
                    u32::from_le_bytes(bytes[room_ptr..room_ptr + 4].try_into().ok()?) as usize;
                if name_ptr < bytes.len() {
                    let end = bytes[name_ptr..]
                        .iter()
                        .position(|&b| b == 0)
                        .map(|d| name_ptr + d)
                        .unwrap_or(bytes.len());
                    if let Ok(name) = std::str::from_utf8(&bytes[name_ptr..end]) {
                        if name == target {
                            return Some(idx as i32);
                        }
                    }
                }
            }
            return None;
        }
        pos = start.saturating_add(sz);
    }
    None
}

fn main() {
    if let Err(err) = run() {
        eprintln!("yellow_miniboss_tas: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut data_path: Option<PathBuf> = None;
    let mut save_dir: Option<PathBuf> = None;
    let mut headless = false;
    let mut test_room = false;
    let mut tas_enabled = true;
    let mut verbose = false;
    let mut volume: f32 = 1.0;
    let mut max_frames: Option<u64> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => headless = true,
            "--test-room" => test_room = true,
            "--tas-off" => tas_enabled = false,
            "--verbose" | "-v" => verbose = true,
            "--save-dir" => {
                save_dir = args.next().map(PathBuf::from);
            }
            "--volume" => {
                if let Some(v) = args.next() {
                    let parsed = if let Some(pct) = v.strip_suffix('%') {
                        pct.parse::<f32>().ok().map(|p| p / 100.0)
                    } else {
                        v.parse::<f32>().ok()
                    };
                    if let Some(val) = parsed {
                        volume = val.clamp(0.0, 2.0);
                    }
                }
            }
            "--max-frames" => {
                max_frames = args.next().and_then(|s| s.parse().ok());
            }
            "--help" | "-h" => {
                println!(
                    "DELTARUNE Ch5 — room_dw_fcastle_yellow_miniboss No-Flower TAS\n\
                     Usage: yellow_miniboss_tas <data.win> [options]\n\n\
                     Hotkeys (windowed mode):\n\
                       F9   Toggle TAS ON / OFF (instant manual control)\n\
                       F8   Mute / unmute audio\n\
                       F4   Toggle fullscreen\n\n\
                     Options:\n\
                       --save-dir <dir>    Custom save directory\n\
                       --volume <0..1|N%>  Master audio volume (default: 1.0)\n\
                       --tas-off           Start with TAS disabled (press F9 to arm)\n\
                       --test-room         Warp straight to room_dw_fcastle_yellow_miniboss\n\
                       --headless          Run without window (verification mode)\n\
                       --max-frames <N>    Stop after N frames\n\
                       --verbose           Print frame-by-frame TAS telemetry"
                );
                return Ok(());
            }
            _ => data_path = Some(PathBuf::from(arg)),
        }
    }

    let path = data_path.unwrap_or_else(|| PathBuf::from("../ch5/data.win"));
    let bytes = std::fs::read(&path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    let mut vm = Vm::read_game(&bytes)?;

    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("ios") => vm.set_target_os(1),
        Some("unx") => vm.set_target_os(6),
        Some("droid") => vm.set_target_os(4),
        _ => {}
    }

    vm.set_game_directory(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf(),
    );
    if let Some(dir) = save_dir {
        vm.set_save_directory(dir);
    }

    let target_room_id = find_room_index(&bytes, TARGET_ROOM);
    let tas = YellowMinibossTas::new(tas_enabled, verbose);

    if headless {
        run_headless(
            vm,
            tas,
            if test_room { target_room_id } else { None },
            max_frames.unwrap_or(1800),
        )
    } else {
        #[cfg(feature = "window")]
        {
            run_windowed(
                vm,
                tas,
                if test_room { target_room_id } else { None },
                volume,
                max_frames,
            )
        }
        #[cfg(not(feature = "window"))]
        {
            let _ = volume;
            Err(Error::new(
                "built without `window` feature; re-run without --no-default-features or pass --headless",
            ))
        }
    }
}

fn warp_to_target_room(vm: &mut Vm, room_id: Option<i32>) -> Result<()> {
    let room_id =
        room_id.ok_or_else(|| Error::new(format!("room {TARGET_ROOM} not found in archive")))?;
    // Ensure Susie & Ralsei are in the party and platswap statues are unlocked when warping directly.
    let _ = vm.execute_named("gml_Script_scr_getchar", vec![gmvm::Value::Real(2.0)]);
    let _ = vm.execute_named("gml_Script_scr_getchar", vec![gmvm::Value::Real(3.0)]);
    let _ = vm.execute_named(
        "gml_Script_scr_flag_set",
        vec![gmvm::Value::Real(24.0), gmvm::Value::Real(1.0)],
    );
    vm.goto_room_index(room_id)?;
    Ok(())
}

fn run_headless(
    mut vm: Vm,
    mut tas: YellowMinibossTas,
    test_room_id: Option<i32>,
    max_frames: u64,
) -> Result<()> {
    vm.start_game()?;
    if let Some(rid) = test_room_id {
        for _ in 0..3 {
            vm.tick()?;
        }
        warp_to_target_room(&mut vm, Some(rid))?;
    }

    let mut swapped_for_test = false;
    let mut placed_on_deck = false;

    for frame in 0..max_frames {
        if vm.ended() {
            break;
        }
        if test_room_id.is_some() {
            if !swapped_for_test {
                // Walk up to obj_platswap_statue at (2780, 1040) and press Z to enter 2D platformer mode.
                vm.key(VK_UP, frame >= 4 && frame < 35);
                vm.key(VK_Z, frame == 36 || frame == 37);
                if read_player(&vm).is_some() {
                    swapped_for_test = true;
                    vm.key(VK_UP, false);
                    vm.key(VK_Z, false);
                }
            }
            if swapped_for_test && !placed_on_deck {
                if let Some(p) = read_player(&vm) {
                    placed_on_deck = true;
                    eprintln!(
                        "[TEST f={frame}] Entered 2D platformer mode! obj_plat_player at ({:.1}, {:.1}) gnd={}",
                        p.x, p.y, p.grounded
                    );
                }
            }
            if placed_on_deck && tas.phase == TasPhase::Armed {
                if let Some(p) = read_player(&vm) {
                    if p.y > 785.0 {
                        // Walk left to x~2590, jump up to slash obj_slashpusher at (2580, 960)
                        let go_left = p.x > 2600.0;
                        let go_right = p.x < 2570.0;
                        let jump = p.grounded && p.x <= 2620.0 && p.x >= 2560.0
                            || (!p.grounded && p.vspeed < 0.0 && p.y > 820.0);
                        let slash = !p.grounded && p.y <= 1040.0 && p.y >= 900.0 && (frame % 6) < 2;
                        vm.key(VK_LEFT, go_left);
                        vm.key(VK_RIGHT, go_right);
                        vm.key(VK_X, jump);
                        vm.key(VK_Z, slash);
                    } else {
                        vm.key(VK_LEFT, false);
                        vm.key(VK_RIGHT, false);
                        vm.key(VK_X, false);
                        vm.key(VK_Z, false);
                    }
                }
            }
        }
        tas.step(&mut vm, frame);
        vm.tick()?;
        if tas.phase == TasPhase::Done {
            eprintln!("[HEADLESS] Completed cleanly at frame {frame}!");
            break;
        }
    }

    let flowers = read_flowers(&vm);
    let ruined = flowers.iter().filter(|f| f.con > 0).count();
    let boss_con = read_first_num(&vm, "obj_plat_enm_yellow_miniboss", "con").unwrap_or(-1.0);
    let dwcl_con = read_first_num(&vm, "obj_ch5_DWCL01", "con").unwrap_or(-1.0);
    let dwcl_ruined = read_first_num(&vm, "obj_ch5_DWCL01", "flower_ruined").unwrap_or(-1.0);
    eprintln!(
        "[HEADLESS SUMMARY] room={} phase={:?} flowers_ruined={}/{} boss_con={} dwcl_con={} dwcl_flower_ruined={}",
        vm.room_name(),
        tas.phase,
        ruined,
        flowers.len(),
        boss_con,
        dwcl_con,
        dwcl_ruined
    );
    Ok(())
}

#[cfg(feature = "window")]
fn run_windowed(
    mut vm: Vm,
    mut tas: YellowMinibossTas,
    test_room_id: Option<i32>,
    initial_volume: f32,
    max_frames: Option<u64>,
) -> Result<()> {
    use sdl2::event::Event;
    use sdl2::keyboard::Keycode;
    use sdl2::pixels::PixelFormatEnum;
    use std::time::{Duration, Instant};

    sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "0");
    let sdl = sdl2::init().map_err(Error::new)?;
    let video = sdl.video().map_err(Error::new)?;
    let desktop = video
        .current_display_mode(0)
        .ok()
        .map(|mode| (mode.w.max(1) as u32, mode.h.max(1) as u32));
    if let Some((dw, dh)) = desktop {
        vm.set_display_size(dw, dh);
    }

    let master_volume = Arc::new(AtomicU32::new(initial_volume.to_bits()));
    let mut muted = false;
    let audio = match open_audio(&sdl, vm.audio_output(), Arc::clone(&master_volume)) {
        Ok(device) => {
            vm.use_audio_device_clock();
            eprintln!(
                "yellow_miniboss_tas: audio ready ({} Hz, {}ch)",
                device.spec().freq,
                device.spec().channels
            );
            Some(device)
        }
        Err(error) => {
            eprintln!("yellow_miniboss_tas: audio unavailable ({error})");
            None
        }
    };

    vm.start_game()?;
    if let Some(rid) = test_room_id {
        for _ in 0..3 {
            vm.tick()?;
        }
        warp_to_target_room(&mut vm, Some(rid))?;
    }

    let (init_w, init_h) = scaled_window_size(&vm, desktop);
    let mut window = video
        .window(
            &format!("DELTARUNE Ch5 — {}", tas.status_label()),
            init_w.clamp(1, 4096),
            init_h.clamp(1, 4096),
        )
        .position_centered()
        .resizable()
        .build()
        .map_err(|e| Error::new(e.to_string()))?;

    let mut event_pump = sdl.event_pump().map_err(Error::new)?;
    if let Some(audio) = &audio {
        audio.resume();
    }

    #[cfg(feature = "gpu")]
    let mut gpu = match gmvm::gpu::GpuPresenter::new(&window, init_w, init_h) {
        Ok(presenter) => {
            eprintln!(
                "yellow_miniboss_tas: wgpu GPU accelerated ({})",
                presenter.adapter_name()
            );
            Some(presenter)
        }
        Err(err) => {
            eprintln!("yellow_miniboss_tas: wgpu unavailable ({err}), falling back to SDL2");
            None
        }
    };
    #[cfg(not(feature = "gpu"))]
    let mut gpu: Option<()> = None;

    let mut last_title = String::new();
    let mut fullscreen = false;

    if gpu.is_some() {
        #[cfg(feature = "gpu")]
        {
            let gpu = gpu.as_mut().unwrap();
            let mut next_frame = Instant::now();
            let mut last_tick: Option<Instant> = None;
            let mut frames = 0u64;
            while !vm.ended() && max_frames.is_none_or(|lim| frames < lim) {
                for event in event_pump.poll_iter() {
                    match event {
                        Event::Quit { .. } => return Ok(()),
                        Event::Window {
                            win_event:
                                sdl2::event::WindowEvent::Resized(w, h)
                                | sdl2::event::WindowEvent::SizeChanged(w, h),
                            ..
                        } => {
                            if w > 0 && h > 0 {
                                gpu.resize(w as u32, h as u32);
                            }
                        }
                        Event::Window {
                            win_event: sdl2::event::WindowEvent::FocusLost,
                            ..
                        } => {
                            if !tas.is_controlling(&vm) {
                                vm.clear_input();
                            }
                        }
                        Event::KeyDown {
                            keycode: Some(Keycode::F9),
                            repeat: false,
                            ..
                        } => {
                            tas.toggle(&mut vm);
                        }
                        Event::KeyDown {
                            keycode: Some(Keycode::F8),
                            repeat: false,
                            ..
                        } => {
                            muted = !muted;
                            let v = if muted { 0.0_f32 } else { initial_volume };
                            master_volume.store(v.to_bits(), Ordering::Relaxed);
                            eprintln!(
                                "yellow_miniboss_tas: audio {}",
                                if muted { "MUTED" } else { "UNMUTED" }
                            );
                        }
                        Event::KeyDown {
                            keycode: Some(Keycode::F4),
                            repeat: false,
                            ..
                        } => {
                            fullscreen = !fullscreen;
                            let mode = if fullscreen {
                                sdl2::video::FullscreenType::Desktop
                            } else {
                                sdl2::video::FullscreenType::Off
                            };
                            let _ = window.set_fullscreen(mode);
                        }
                        Event::KeyDown {
                            keycode: Some(kc),
                            repeat: false,
                            ..
                        } => {
                            if !tas.is_controlling(&vm) {
                                if let Some(vk) = keycode_to_vk(kc) {
                                    vm.key(vk, true);
                                }
                            }
                        }
                        Event::KeyUp {
                            keycode: Some(kc), ..
                        } => {
                            if !tas.is_controlling(&vm) {
                                if let Some(vk) = keycode_to_vk(kc) {
                                    vm.key(vk, false);
                                }
                            }
                        }
                        _ => {}
                    }
                }

                tas.step(&mut vm, frames);

                let desired_title = format!(
                    "DELTARUNE Ch5 — {} [{}]",
                    tas.status_label(),
                    vm.room_name()
                );
                if desired_title != last_title {
                    let _ = window.set_title(&desired_title);
                    last_title = desired_title;
                }

                let tick_now = Instant::now();
                let delta_us = last_tick.map_or_else(
                    || 1_000_000.0 / vm.frame_rate().max(1.0),
                    |prev| tick_now.saturating_duration_since(prev).as_secs_f64() * 1_000_000.0,
                );
                last_tick = Some(tick_now);
                vm.set_delta_time_us(delta_us);
                vm.tick()?;
                let (dw, dh) = window.drawable_size();
                gpu.resize(dw, dh);
                if let Some(frame) = vm.frame() {
                    let (fw, fh) = frame.dimensions();
                    gpu.present(frame.pixels(), fw, fh)?;
                }
                frames += 1;
                let step = Duration::from_secs_f64(1.0 / vm.frame_rate().max(1.0));
                next_frame += step;
                let now = Instant::now();
                if let Some(delay) = next_frame.checked_duration_since(now) {
                    if delay > Duration::from_millis(2) {
                        std::thread::sleep(delay - Duration::from_millis(1));
                    }
                    while Instant::now() < next_frame {
                        std::hint::spin_loop();
                    }
                } else if now.saturating_duration_since(next_frame) > step * 2 {
                    next_frame = now;
                }
            }
            return Ok(());
        }
    }

    let mut renderer = window
        .into_canvas()
        .build()
        .map_err(|e| Error::new(e.to_string()))?;
    let textures = renderer.texture_creator();
    let mut texture = None;
    let mut current_size = (0, 0);
    let mut next_frame = Instant::now();
    let mut last_tick: Option<Instant> = None;
    let mut frames = 0u64;
    while !vm.ended() && max_frames.is_none_or(|lim| frames < lim) {
        for event in event_pump.poll_iter() {
            match event {
                Event::Quit { .. } => return Ok(()),
                Event::KeyDown {
                    keycode: Some(Keycode::F9),
                    repeat: false,
                    ..
                } => {
                    tas.toggle(&mut vm);
                }
                Event::KeyDown {
                    keycode: Some(Keycode::F8),
                    repeat: false,
                    ..
                } => {
                    muted = !muted;
                    let v = if muted { 0.0_f32 } else { initial_volume };
                    master_volume.store(v.to_bits(), Ordering::Relaxed);
                    eprintln!(
                        "yellow_miniboss_tas: audio {}",
                        if muted { "MUTED" } else { "UNMUTED" }
                    );
                }
                Event::KeyDown {
                    keycode: Some(Keycode::F4),
                    repeat: false,
                    ..
                } => {
                    fullscreen = !fullscreen;
                    let mode = if fullscreen {
                        sdl2::video::FullscreenType::Desktop
                    } else {
                        sdl2::video::FullscreenType::Off
                    };
                    let _ = renderer.window_mut().set_fullscreen(mode);
                }
                Event::KeyDown {
                    keycode: Some(kc),
                    repeat: false,
                    ..
                } => {
                    if !tas.is_controlling(&vm) {
                        if let Some(vk) = keycode_to_vk(kc) {
                            vm.key(vk, true);
                        }
                    }
                }
                Event::KeyUp {
                    keycode: Some(kc), ..
                } => {
                    if !tas.is_controlling(&vm) {
                        if let Some(vk) = keycode_to_vk(kc) {
                            vm.key(vk, false);
                        }
                    }
                }
                _ => {}
            }
        }
        tas.step(&mut vm, frames);
        let desired_title = format!(
            "DELTARUNE Ch5 — {} [{}]",
            tas.status_label(),
            vm.room_name()
        );
        if desired_title != last_title {
            let _ = renderer.window_mut().set_title(&desired_title);
            last_title = desired_title;
        }
        let tick_now = Instant::now();
        let delta_us = last_tick.map_or_else(
            || 1_000_000.0 / vm.frame_rate().max(1.0),
            |prev| tick_now.saturating_duration_since(prev).as_secs_f64() * 1_000_000.0,
        );
        last_tick = Some(tick_now);
        vm.set_delta_time_us(delta_us);
        vm.tick()?;
        if let Some(frame) = vm.frame() {
            let dims = frame.dimensions();
            if current_size != dims {
                texture = Some(
                    textures
                        .create_texture_streaming(PixelFormatEnum::ABGR8888, dims.0, dims.1)
                        .map_err(|e| Error::new(e.to_string()))?,
                );
                current_size = dims;
            }
            if let Some(tex) = texture.as_mut() {
                tex.update(None, frame.pixels(), dims.0 as usize * 4)
                    .map_err(|e| Error::new(e.to_string()))?;
                renderer.clear();
                renderer.copy(tex, None, None).map_err(Error::new)?;
                renderer.present();
            }
        }
        frames += 1;
        let step = Duration::from_secs_f64(1.0 / vm.frame_rate().max(1.0));
        next_frame += step;
        let now = Instant::now();
        if let Some(delay) = next_frame.checked_duration_since(now) {
            if delay > Duration::from_millis(2) {
                std::thread::sleep(delay - Duration::from_millis(1));
            }
            while Instant::now() < next_frame {
                std::hint::spin_loop();
            }
        } else if now.saturating_duration_since(next_frame) > step * 2 {
            next_frame = now;
        }
    }
    Ok(())
}

#[cfg(feature = "window")]
fn keycode_to_vk(kc: sdl2::keyboard::Keycode) -> Option<i32> {
    use sdl2::keyboard::Keycode;
    Some(match kc {
        Keycode::Left => VK_LEFT,
        Keycode::Up => VK_UP,
        Keycode::Right => VK_RIGHT,
        Keycode::Down => VK_DOWN,
        Keycode::Z => VK_Z,
        Keycode::X => VK_X,
        Keycode::C => VK_C,
        Keycode::Return | Keycode::KpEnter => VK_RETURN,
        Keycode::LShift | Keycode::RShift => VK_SHIFT,
        Keycode::LCtrl | Keycode::RCtrl => VK_CONTROL,
        Keycode::Escape => VK_ESCAPE,
        Keycode::Space => 32,
        Keycode::Backspace => 8,
        Keycode::Tab => 9,
        Keycode::W => 'W' as i32,
        Keycode::A => 'A' as i32,
        Keycode::S => 'S' as i32,
        Keycode::D => 'D' as i32,
        _ => return None,
    })
}

#[cfg(feature = "window")]
struct DeviceMixer {
    source: gmvm::AudioOutput,
    rate: u32,
    master_volume: Arc<AtomicU32>,
}

#[cfg(feature = "window")]
impl sdl2::audio::AudioCallback for DeviceMixer {
    type Channel = f32;
    fn callback(&mut self, samples: &mut [f32]) {
        self.source.render(self.rate, samples);
        let gain = f32::from_bits(self.master_volume.load(Ordering::Relaxed));
        if (gain - 1.0).abs() > f32::EPSILON {
            for s in samples.iter_mut() {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
        }
    }
}

#[cfg(feature = "window")]
fn open_audio(
    sdl: &sdl2::Sdl,
    source: gmvm::AudioOutput,
    master_volume: Arc<AtomicU32>,
) -> Result<sdl2::audio::AudioDevice<DeviceMixer>> {
    let audio = sdl.audio().map_err(Error::new)?;
    let spec = sdl2::audio::AudioSpecDesired {
        freq: Some(gmvm::SAMPLE_RATE as i32),
        channels: Some(2),
        samples: Some(512),
    };
    let device = audio
        .open_playback(None, &spec, |spec| DeviceMixer {
            source,
            rate: spec.freq as u32,
            master_volume,
        })
        .map_err(Error::new)?;
    if device.spec().channels != 2 {
        return Err(Error::new("SDL2 could not provide stereo audio"));
    }
    Ok(device)
}

#[cfg(feature = "window")]
fn scaled_window_size(vm: &Vm, desktop: Option<(u32, u32)>) -> (u32, u32) {
    let (width, height) = vm.window_size();
    if vm.has_explicit_window_size() {
        return (width, height);
    }
    if let Some((dw, dh)) = desktop {
        let max_w = (dw * 9 / 10).max(width);
        let max_h = (dh * 9 / 10).max(height);
        let scale = (max_w / width.max(1)).min(max_h / height.max(1)).max(1);
        return (width.saturating_mul(scale), height.saturating_mul(scale));
    }
    (width, height)
}
