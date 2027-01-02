use gmvm::{Error, Result, Value, Vm};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// Virtual key codes matching gmvm
const VK_LEFT: i32 = 37;
const VK_UP: i32 = 38;
const VK_RIGHT: i32 = 39;
const VK_DOWN: i32 = 40;
const VK_Z: i32 = 90;
const VK_X: i32 = 88;
const VK_C: i32 = 67;

#[derive(Clone, Debug, Default)]
struct Keys {
    left: bool,
    right: bool,
    up: bool,
    down: bool,
    z: bool,
    x: bool,
    c: bool,
}

impl Keys {
    fn apply(&self, vm: &mut Vm, prev: &mut Keys) {
        let pairs = [
            (VK_LEFT, self.left, &mut prev.left),
            (VK_RIGHT, self.right, &mut prev.right),
            (VK_UP, self.up, &mut prev.up),
            (VK_DOWN, self.down, &mut prev.down),
            (VK_Z, self.z, &mut prev.z),
            (VK_X, self.x, &mut prev.x),
            (VK_C, self.c, &mut prev.c),
        ];
        for (vk, want, cur) in pairs {
            if want != *cur {
                vm.key(vk, want);
                *cur = want;
            }
        }
    }
}

#[derive(Clone, Debug)]
struct InstInfo {
    id: i32,
    vars: HashMap<String, f64>,
    raw: HashMap<String, String>,
}

impl InstInfo {
    fn f(&self, key: &str) -> f64 {
        self.vars.get(key).copied().unwrap_or(0.0)
    }
    fn i(&self, key: &str) -> i32 {
        self.f(key).round() as i32
    }
}

fn parse_watch(s: &str) -> Vec<InstInfo> {
    if s.is_empty() || s.ends_with(": unknown") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for entry in s.split(" | ") {
        let Some((id_str, rest)) = entry.split_once('[') else {
            continue;
        };
        let Ok(id) = id_str.trim().parse::<i32>() else {
            continue;
        };
        let body = rest.strip_suffix(']').unwrap_or(rest);
        let mut vars = HashMap::new();
        let mut raw = HashMap::new();
        for tok in body.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') {
                raw.insert(k.to_string(), v.to_string());
                if let Ok(num) = v.parse::<f64>() {
                    if num.is_finite() {
                        vars.insert(k.to_string(), num);
                    }
                } else if v == "true" {
                    vars.insert(k.to_string(), 1.0);
                } else if v == "false" {
                    vars.insert(k.to_string(), 0.0);
                }
            }
        }
        out.push(InstInfo { id, vars, raw });
    }
    out
}

fn watch(vm: &Vm, obj: &str, fields: &[&str]) -> Vec<InstInfo> {
    let fvec: Vec<String> = fields.iter().map(|s| (*s).to_string()).collect();
    parse_watch(&vm.debug_watch(obj, &fvec))
}

fn global_f64(vm: &Vm, name: &str) -> f64 {
    vm.globals.get(name).map(|v| v.real()).unwrap_or(0.0)
}

fn global_i32(vm: &Vm, name: &str) -> i32 {
    global_f64(vm, name).round() as i32
}

fn global_arr_f64(vm: &Vm, name: &str, idx: usize) -> f64 {
    match vm.globals.get(name) {
        Some(Value::Array(arr)) => arr.borrow().get(idx).map(|v| v.real()).unwrap_or(0.0),
        _ => 0.0,
    }
}

#[derive(Clone, Debug)]
struct Bullet {
    obj: i32,
    x: f64,
    y: f64,
    bl: f64,
    bt: f64,
    br: f64,
    bb: f64,
    vx: f64,
    vy: f64,
    angle: f64,
    active: bool,
    est_vx: f64,
    est_vy: f64,
}

impl Bullet {
    fn eff_vx(&self) -> f64 {
        if self.vx.abs() > 1e-4 || self.vy.abs() > 1e-4 {
            self.vx
        } else {
            self.est_vx
        }
    }
    fn eff_vy(&self) -> f64 {
        if self.vx.abs() > 1e-4 || self.vy.abs() > 1e-4 {
            self.vy
        } else {
            self.est_vy
        }
    }
}

struct KnightTas {
    frame: u64,
    prev_keys: Keys,
    _slot: i32,
    verbose: bool,
    dump_hits: Option<PathBuf>,
    // Tracking state
    last_room: String,
    seen_knight_battle: bool,
    battle_won: bool,
    hits_taken: u32,
    prev_party_hp: [f64; 4],
    prev_knight_hp: f64,
    last_mnfight: i32,
    last_myfight: i32,
    last_turn: i32,
    hold_breath_done: bool,
    menu_cooldown: u32,
    attack_frames: u32,
    prev_bullet_pos: HashMap<i32, (f64, f64)>,
    last_dir: (i32, i32),
    prev_rot_aim_dir: Option<f64>,
    bmenu1_stuck: u32,
    dodge_frames: u32,
    turn_bullet_types: std::collections::BTreeSet<String>,
    ow_frames: u32,
    prev_buster_pos: Option<(i32, f64, f64)>,
    buster_pressed_id: i32,
    attack_bars_pressed: [bool; 8],
    prev_boltframe: Vec<f64>,
    knight_obj_names: HashMap<i32, String>,
}

impl KnightTas {
    fn new(slot: i32, verbose: bool, dump_hits: Option<PathBuf>) -> Self {
        Self {
            frame: 0,
            prev_keys: Keys::default(),
            _slot: slot,
            verbose,
            dump_hits,
            last_room: String::new(),
            seen_knight_battle: false,
            battle_won: false,
            hits_taken: 0,
            prev_party_hp: [0.0; 4],
            prev_knight_hp: -1.0,
            last_mnfight: -1,
            last_myfight: -1,
            last_turn: -1,
            hold_breath_done: false,
            menu_cooldown: 0,
            attack_frames: 0,
            prev_bullet_pos: HashMap::new(),
            last_dir: (0, 0),
            prev_rot_aim_dir: None,
            bmenu1_stuck: 0,
            dodge_frames: 0,
            turn_bullet_types: std::collections::BTreeSet::new(),
            ow_frames: 0,
            prev_buster_pos: None,
            buster_pressed_id: -1,
            attack_bars_pressed: [false; 8],
            prev_boltframe: Vec::new(),
            knight_obj_names: HashMap::new(),
        }
    }

    fn load_object_names(&mut self, data_win: &[u8]) {
        // Parse OBJT names directly from data.win for clear telemetry & specialized attack handling
        if data_win.len() < 16 {
            return;
        }
        let mut pos = 8usize;
        while pos + 8 <= data_win.len() {
            let tag = &data_win[pos..pos + 4];
            let sz = u32::from_le_bytes(data_win[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if tag == b"OBJT" && pos + 8 + sz <= data_win.len() {
                let base = pos + 8;
                let cnt = u32::from_le_bytes(data_win[base..base + 4].try_into().unwrap()) as usize;
                for i in 0..cnt {
                    let off = base + 4 + i * 4;
                    if off + 4 > data_win.len() {
                        break;
                    }
                    let ptr =
                        u32::from_le_bytes(data_win[off..off + 4].try_into().unwrap()) as usize;
                    if ptr + 4 <= data_win.len() {
                        let sptr =
                            u32::from_le_bytes(data_win[ptr..ptr + 4].try_into().unwrap()) as usize;
                        if sptr < data_win.len() {
                            if let Some(nul) = data_win[sptr..].iter().position(|&b| b == 0) {
                                let name = String::from_utf8_lossy(&data_win[sptr..sptr + nul])
                                    .into_owned();
                                self.knight_obj_names.insert(i as i32, name);
                            }
                        }
                    }
                }
                break;
            }
            pos = pos.saturating_add(8 + sz);
        }
    }

    fn obj_name(&self, obj_idx: i32) -> &str {
        self.knight_obj_names
            .get(&obj_idx)
            .map(String::as_str)
            .unwrap_or("?")
    }

    fn step(&mut self, vm: &mut Vm) {
        let loc = vm.game_location();
        let room = loc.rsplit(" / ").next().unwrap_or(&loc).to_string();
        if room != self.last_room {
            if self.verbose {
                eprintln!(
                    "[f{:05}] ROOM -> {room} (plot={})",
                    self.frame,
                    global_i32(vm, "plot")
                );
            }
            self.last_room = room.clone();
            self.ow_frames = 0;
        }

        let fighting = global_i32(vm, "fighting");
        let interact = global_i32(vm, "interact");
        let myfight = global_i32(vm, "myfight");
        let mnfight = global_i32(vm, "mnfight");
        let bmenuno = global_i32(vm, "bmenuno");
        let charturn = global_i32(vm, "charturn");
        let tension = global_f64(vm, "tension");

        // Monitor party HP & Knight HP
        let party_hp = [
            global_arr_f64(vm, "hp", 0),
            global_arr_f64(vm, "hp", 1),
            global_arr_f64(vm, "hp", 2),
            global_arr_f64(vm, "hp", 3),
        ];
        let knight_list = watch(
            vm,
            "obj_knight_enemy",
            &[
                "myattack",
                "attack",
                "turn",
                "con",
                "phase",
                "finalattack",
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
            ],
        );
        let in_knight_battle = fighting == 1 && !knight_list.is_empty();
        if in_knight_battle && !self.seen_knight_battle {
            self.seen_knight_battle = true;
            self.prev_party_hp = party_hp;
            self.prev_knight_hp = global_arr_f64(vm, "monsterhp", 0);
            self.hold_breath_done = false;
            eprintln!(
                "[f{:05}] === KNIGHT BATTLE STARTED! Party HP={:?} Knight HP={} ===",
                self.frame,
                &party_hp[1..4],
                self.prev_knight_hp
            );
        }

        if self.seen_knight_battle && in_knight_battle {
            for ch in 1..=3 {
                if self.prev_party_hp[ch] > 0.0 && party_hp[ch] < self.prev_party_hp[ch] {
                    self.hits_taken += 1;
                    let dmg = self.prev_party_hp[ch] - party_hp[ch];
                    let k = &knight_list[0];
                    eprintln!(
                        "[f{:05}] !!! HIT #{}: char {ch} took {dmg} dmg (HP {} -> {}) | mnfight={mnfight} turn={} attack={} myattack={} dodge_f={} !!!",
                        self.frame,
                        self.hits_taken,
                        self.prev_party_hp[ch],
                        party_hp[ch],
                        k.i("turn"),
                        k.i("attack"),
                        k.i("myattack"),
                        self.dodge_frames
                    );
                    self.dump_hit_debug(vm);
                }
            }
            self.prev_party_hp = party_hp;

            let khp = global_arr_f64(vm, "monsterhp", 0);
            if (khp - self.prev_knight_hp).abs() > 0.5 {
                if self.verbose {
                    eprintln!(
                        "[f{:05}] Knight HP: {} -> {} (delta {})",
                        self.frame,
                        self.prev_knight_hp,
                        khp,
                        khp - self.prev_knight_hp
                    );
                }
                self.prev_knight_hp = khp;
            }
        }

        if self.seen_knight_battle && fighting == 0 && !self.battle_won {
            self.battle_won = true;
            eprintln!(
                "[f{:05}] === KNIGHT BATTLE ENDED! hits_taken={} Party HP={:?} room={room} ===",
                self.frame,
                self.hits_taken,
                &party_hp[1..4]
            );
        }

        if self.verbose
            && fighting == 1
            && (mnfight != self.last_mnfight || myfight != self.last_myfight)
        {
            let kinfo = knight_list
                .first()
                .map(|k| {
                    format!(
                        "turn={} atk={} myatk={} con={}",
                        k.i("turn"),
                        k.i("attack"),
                        k.i("myattack"),
                        k.i("con")
                    )
                })
                .unwrap_or_default();
            eprintln!(
                "[f{:05}] BATTLE STATE: myfight={myfight} mnfight={mnfight} bmenu={bmenuno} charturn={charturn} tp={tension:.0} {kinfo}",
                self.frame
            );
            self.last_mnfight = mnfight;
            self.last_myfight = myfight;
        }

        // Dispatch by phase
        let keys = if room == "PLACE_MENU"
            || room.contains("menu")
            || room == "ROOM_INITIALIZE"
            || room == "room_intro"
        {
            self.drive_menu(vm, &room)
        } else if fighting == 1 {
            self.drive_battle(
                vm,
                myfight,
                mnfight,
                bmenuno,
                charturn,
                tension,
                &knight_list,
            )
        } else {
            self.drive_overworld(vm, &room, interact)
        };

        keys.apply(vm, &mut self.prev_keys);
        self.frame += 1;
    }

    fn dump_hit_debug(&self, vm: &Vm) {
        let hearts = watch(
            vm,
            "obj_heart",
            &[
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "wspeed",
                "inv",
            ],
        );
        let boxes = watch(
            vm,
            "obj_growtangle",
            &[
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "image_xscale",
                "image_yscale",
                "image_angle",
            ],
        );
        if let Some(h) = hearts.first() {
            eprintln!(
                "  HEART: pos=({:.1},{:.1}) bbox=[{:.1},{:.1},{:.1},{:.1}] spd={:.1}",
                h.f("x"),
                h.f("y"),
                h.f("bbox_left"),
                h.f("bbox_top"),
                h.f("bbox_right"),
                h.f("bbox_bottom"),
                h.f("wspeed")
            );
        }
        if let Some(b) = boxes.first() {
            eprintln!(
                "  BOX: pos=({:.1},{:.1}) bbox=[{:.1},{:.1},{:.1},{:.1}] angle={:.1}",
                b.f("x"),
                b.f("y"),
                b.f("bbox_left"),
                b.f("bbox_top"),
                b.f("bbox_right"),
                b.f("bbox_bottom"),
                b.f("image_angle")
            );
        }
        let bullets = watch(
            vm,
            "obj_bulletparent",
            &[
                "object_index",
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "hspeed",
                "vspeed",
                "image_angle",
                "active",
                "damage",
                "sprite_index",
            ],
        );
        let hx = hearts.first().map(|h| h.f("x") + 8.0).unwrap_or(0.0);
        let hy = hearts.first().map(|h| h.f("y") + 8.0).unwrap_or(0.0);
        let mut nearby: Vec<_> = bullets
            .into_iter()
            .filter(|b| b.i("sprite_index") >= 0)
            .collect();
        nearby.sort_by(|a, b| {
            let da = (a.f("x") - hx).hypot(a.f("y") - hy);
            let db = (b.f("x") - hx).hypot(b.f("y") - hy);
            da.total_cmp(&db)
        });
        for b in nearby.iter().take(8) {
            let name = self.obj_name(b.i("object_index"));
            eprintln!(
                "  BULLET {name} id={} pos=({:.1},{:.1}) bbox=[{:.0},{:.0},{:.0},{:.0}] v=({:.1},{:.1}) ang={:.1} act={} dmg={:.0}",
                b.id,
                b.f("x"),
                b.f("y"),
                b.f("bbox_left"),
                b.f("bbox_top"),
                b.f("bbox_right"),
                b.f("bbox_bottom"),
                b.f("hspeed"),
                b.f("vspeed"),
                b.f("image_angle"),
                b.i("active"),
                b.f("damage")
            );
        }
        if let Some(dir) = &self.dump_hits {
            let _ = std::fs::create_dir_all(dir);
            if let Some(frame) = vm.frame() {
                let p = dir.join(format!("hit_{:02}_f{:05}.png", self.hits_taken, self.frame));
                if let Ok(f) = std::fs::File::create(&p) {
                    let _ = frame.write_png(f);
                }
            }
        }
    }

    fn drive_menu(&mut self, vm: &Vm, room: &str) -> Keys {
        let mut k = Keys::default();
        if room == "PLACE_MENU" {
            let menus = watch(vm, "DEVICE_MENU", &["MENU_NO", "MENUCOORD"]);
            if self.verbose && self.frame % 30 == 0 {
                eprintln!(
                    "[f{:05}] MENU: {:?}",
                    self.frame,
                    menus.first().map(|m| &m.raw)
                );
            }
            // Select save slot 0 (or self.slot) by pulsing Z
            if self.frame > 20 && self.frame % 12 == 0 {
                k.z = true;
            }
        } else if self.frame % 10 == 0 {
            k.z = true;
        }
        k
    }

    fn drive_overworld(&mut self, vm: &Vm, room: &str, interact: i32) -> Keys {
        self.ow_frames += 1;
        let mut k = Keys::default();
        let writers = watch(vm, "obj_writer", &["x"]);
        let has_text = !writers.is_empty();

        if self.battle_won {
            // Post-battle cutscene: hold C + tap Z/X to advance cleanly or just watch
            return k;
        }

        // If dialogue/cutscene is active, skip fast with C held + alternating Z/X
        if interact != 0 || has_text {
            k.c = true;
            k.z = self.frame % 4 == 0;
            k.x = self.frame % 4 == 2;
            return k;
        }

        // Walk forward from the save point toward the Roaring Knight!
        let mc = watch(vm, "obj_mainchara", &["x", "y"]);
        if let Some(p) = mc.first() {
            let (px, py) = (p.f("x"), p.f("y"));
            if self.verbose && self.ow_frames % 30 == 1 {
                eprintln!(
                    "[f{:05}] OW {room}: mainchara=({px:.1}, {py:.1})",
                    self.frame
                );
            }
            // Check DELTARUNE Auto-Run setting (global.flag[11]):
            // if Auto-Run is enabled (1), holding X makes Kris walk slowly!
            let auto_run = global_arr_f64(vm, "flag", 11) >= 0.5;
            k.x = !auto_run;
            match room {
                "room_dw_backstage" => {
                    // Check door/exit direction; log will show exact coordinates
                    // In room_dw_backstage, exit to snow zone is UP/RIGHT — we'll tune exact waypoints after first probe!
                    k.right = true;
                }
                "room_dw_snow_zone"
                | "room_dw_snow_zone_battle"
                | "room_dw_snow_zone_east_door" => {
                    k.right = true;
                }
                _ => {
                    k.right = true;
                }
            }
        }
        k
    }

    fn drive_battle(
        &mut self,
        vm: &Vm,
        myfight: i32,
        mnfight: i32,
        bmenuno: i32,
        charturn: i32,
        tension: f64,
        knight_list: &[InstInfo],
    ) -> Keys {
        let mut k = Keys::default();

        // Enemy bullet turn!
        if mnfight == 2 {
            self.dodge_frames += 1;
            return self.drive_dodge(vm, knight_list);
        }
        if self.dodge_frames > 0 {
            if self.verbose {
                eprintln!(
                    "[f{:05}] END DODGE TURN {} ({} frames): bullet_types={:?}",
                    self.frame,
                    knight_list.first().map(|kn| kn.i("turn")).unwrap_or(-1),
                    self.dodge_frames,
                    self.turn_bullet_types
                );
            }
            self.turn_bullet_types.clear();
            // Let end-of-turn FX (e.g. Turn 5 obj_knight_circle fadeout) finish before menu inputs!
            self.menu_cooldown = 18;
        }
        self.dodge_frames = 0;
        self.prev_bullet_pos.clear();

        // Check active Rude Buster bolt in ANY attack/transition phase (Ch3 requires a single
        // precisely timed Z press right before impact for max +30 bonus damage; early mashing fails!)
        if let Some(press_z) = self.drive_rudebuster(vm, knight_list) {
            k.z = press_z;
            return k;
        }
        self.prev_buster_pos = None;

        // Enemy dialogue / intro speech / pre-attack transition
        if mnfight == 1 || mnfight == 3 || myfight == 3 || myfight == 4 {
            k.c = true;
            k.z = self.frame % 4 == 0;
            k.x = self.frame % 4 == 2;
            return k;
        }

        // Player FIGHT attack bar (myfight == 1): hit exact 150-point critical frame per character!
        if myfight == 1 {
            self.attack_frames += 1;
            let presses = watch(
                vm,
                "obj_attackpress",
                &["active", "bolttimer", "timermax", "pressbuffer"],
            );
            if let Some(ap) = presses.first() {
                k.z = self.drive_attackpress(vm, ap);
                return k;
            }
            return k;
        }
        self.attack_frames = 0;
        self.attack_bars_pressed = [false; 8];
        self.prev_boltframe.clear();

        // Player menu selection (myfight == 0 && mnfight == 0)
        if myfight == 0 && mnfight == 0 {
            if self.menu_cooldown > 0 {
                self.menu_cooldown -= 1;
                return k;
            }
            let turn = knight_list.first().map(|kn| kn.i("turn")).unwrap_or(0);
            if turn != self.last_turn {
                self.last_turn = turn;
            }
            let cur_coord = self.get_bmenucoord(vm, bmenuno, charturn);
            if self.verbose {
                eprintln!(
                    "[f{:05}] MENU: bmenu={bmenuno} char={charturn} coord={cur_coord} tp={tension:.0} hold_breath={}",
                    self.frame, self.hold_breath_done
                );
            }
            if bmenuno == 0 {
                let want_btn = match charturn {
                    0 => {
                        if !self.hold_breath_done {
                            1 // ACT -> Hold Breath
                        } else if tension >= 165.0 {
                            0 // FIGHT when plenty of TP
                        } else {
                            4 // DEFEND (+40 TP)
                        }
                    }
                    1 => {
                        if tension >= 125.0 {
                            1 // MAGIC -> Rude Buster!
                        } else {
                            0 // FIGHT
                        }
                    }
                    _ => {
                        if self.hold_breath_done {
                            0 // Ralsei: FIGHT after Hold Breath!
                        } else {
                            4 // DEFEND (+40 TP) on Turn 1
                        }
                    }
                };
                if cur_coord == want_btn {
                    k.z = true;
                    self.menu_cooldown = 3;
                } else {
                    let diff = (want_btn - cur_coord).rem_euclid(5);
                    if diff <= 2 {
                        k.right = true;
                    } else {
                        k.left = true;
                    }
                    self.menu_cooldown = 2;
                }
            } else if bmenuno == 1 || bmenuno == 3 || bmenuno == 10 {
                if bmenuno == 1 {
                    self.bmenu1_stuck += 1;
                    if self.bmenu1_stuck > 8 {
                        k.x = true;
                        self.bmenu1_stuck = 0;
                    } else {
                        k.z = true;
                    }
                } else {
                    self.bmenu1_stuck = 0;
                    k.z = true;
                }
                self.menu_cooldown = 3;
            } else if bmenuno == 2 {
                // MAGIC menu (2-column grid) for Susie: 0 = S-Action (left), 1 = Rude Buster (right)!
                if cur_coord == 1 {
                    k.z = true;
                } else if cur_coord % 2 == 0 {
                    k.right = true;
                } else {
                    k.up = true;
                }
                self.menu_cooldown = 3;
            } else if bmenuno == 9 {
                // ACT menu for Kris: 0 = Check, 1 = Hold Breath!
                let want_act = if !self.hold_breath_done { 1 } else { 0 };
                if cur_coord == want_act {
                    k.z = true;
                    if want_act == 1 {
                        self.hold_breath_done = true;
                    }
                } else if cur_coord < want_act {
                    k.right = true;
                } else {
                    k.left = true;
                }
                self.menu_cooldown = 3;
            } else {
                k.z = true;
                self.menu_cooldown = 3;
            }
            return k;
        }

        k.z = self.frame % 6 == 0;
        k
    }

    fn drive_attackpress(&mut self, vm: &Vm, ap: &InstInfo) -> bool {
        if ap.i("active") == 0 {
            return false;
        }
        let pressbuffer = ap.f("pressbuffer");
        if pressbuffer > 0.5 {
            return false;
        }
        let all_vars = vm
            .debug_instance_vars("obj_attackpress")
            .into_iter()
            .find(|(id, _)| *id == ap.id)
            .map(|(_, v)| v)
            .unwrap_or_default();

        if self.verbose && (self.attack_frames == 1 || self.attack_frames == 5) {
            let summary: Vec<String> = all_vars
                .iter()
                .map(|(k, v)| match v {
                    Value::Array(arr) => {
                        let elems: Vec<String> = arr
                            .borrow()
                            .iter()
                            .take(6)
                            .map(|e| format!("{:.1}", e.real()))
                            .collect();
                        format!("{k}=[{}]", elems.join(","))
                    }
                    _ => format!("{k}={v}"),
                })
                .collect();
            eprintln!(
                "[f{:05}] ATTACKPRESS f={}: {}",
                self.frame,
                self.attack_frames,
                summary.join(" ")
            );
        }

        let get_f = |name: &str| -> Option<f64> {
            all_vars
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.real())
        };
        let get_arr = |name: &str| -> Vec<f64> {
            all_vars
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| match v {
                    Value::Array(arr) => arr.borrow().iter().map(Value::real).collect(),
                    _ => Vec::new(),
                })
                .unwrap_or_default()
        };

        let boltframe = get_arr("boltframe");
        let points = get_arr("points");
        let havechar = get_arr("havechar");
        let boltalive = {
            let a = get_arr("boltalive");
            if !a.is_empty() { a } else { get_arr("boltuse") }
        };

        if !boltframe.is_empty() {
            // Detect whether boltframe counts down toward 0 or stays constant vs bolttimer/timer
            let mut is_countdown = false;
            let mut step_est = 1.0_f64;
            if self.prev_boltframe.len() == boltframe.len() {
                for i in 0..boltframe.len() {
                    let delta = self.prev_boltframe[i] - boltframe[i];
                    if delta > 0.1 && delta < 30.0 {
                        is_countdown = true;
                        step_est = delta;
                        break;
                    }
                }
            }
            let cur_timer = get_f("bolttimer")
                .or_else(|| get_f("timer"))
                .or_else(|| get_f("frametimer"))
                .unwrap_or_else(|| (self.attack_frames.saturating_sub(1)) as f64);

            let mut should_press = false;
            let mut hit_idx = None;
            let n = boltframe.len().min(self.attack_bars_pressed.len());
            for i in 0..n {
                if self.attack_bars_pressed[i] {
                    continue;
                }
                if points.get(i).is_some_and(|&p| p > 0.5) {
                    self.attack_bars_pressed[i] = true;
                    continue;
                }
                if havechar.get(i).is_some_and(|&h| h < 0.5) {
                    continue;
                }
                if boltalive.get(i).is_some_and(|&a| a < 0.5) {
                    continue;
                }
                let bf = boltframe[i];
                if !is_countdown && (bf <= 1.0 || bf >= 500.0) {
                    continue;
                }
                let remaining = if is_countdown { bf } else { bf - cur_timer };
                if remaining <= (step_est * 0.5).max(0.5) && remaining >= -3.0 * step_est {
                    should_press = true;
                    hit_idx = Some((i, bf, remaining));
                    break;
                }
            }
            self.prev_boltframe = boltframe.clone();
            if should_press && !self.prev_keys.z {
                if let Some((idx, bf, rem)) = hit_idx {
                    self.attack_bars_pressed[idx] = true;
                    // Mark any simultaneous bar within 1.5 frames as pressed too
                    for j in 0..n {
                        if (boltframe[j] - bf).abs() <= 1.5 {
                            self.attack_bars_pressed[j] = true;
                        }
                    }
                    if self.verbose {
                        eprintln!(
                            "[f{:05}] CRIT PRESS char={idx} mode={} timer={cur_timer:.1} bf={bf:.1} rem={rem:.1}",
                            self.frame,
                            if is_countdown { "countdown" } else { "timer" }
                        );
                    }
                }
                return true;
            }
            return false;
        }

        // Safe fallback if boltframe is absent: periodic rising-edge pulse starting frame 23
        self.attack_frames >= 23 && self.attack_frames % 3 == 2 && !self.prev_keys.z
    }

    fn drive_rudebuster(&mut self, vm: &Vm, knight_list: &[InstInfo]) -> Option<bool> {
        let busters = watch(
            vm,
            "obj_rudebuster_bolt",
            &[
                "x", "y", "hspeed", "vspeed", "speed", "targetx", "targety", "explode", "chosen",
            ],
        );
        let bolt = busters.first()?;
        if bolt.f("explode") >= 0.5 {
            self.prev_buster_pos = None;
            return Some(false);
        }
        let (bx, by) = (bolt.f("x"), bolt.f("y"));
        let (tx, ty) = if bolt.f("targetx") > 1.0 {
            (bolt.f("targetx"), bolt.f("targety"))
        } else if let Some(kn) = knight_list.first() {
            let bl = kn.f("bbox_left");
            let br = kn.f("bbox_right");
            let bt = kn.f("bbox_top");
            let bb = kn.f("bbox_bottom");
            if br > bl && bb > bt {
                (0.5 * (bl + br), 0.5 * (bt + bb))
            } else {
                (kn.f("x") + 40.0, kn.f("y") + 40.0)
            }
        } else {
            (480.0, 200.0)
        };

        let delta_spd = match self.prev_buster_pos {
            Some((pid, px, py)) if pid == bolt.id => (bx - px).hypot(by - py),
            _ => 0.0,
        };
        self.prev_buster_pos = Some((bolt.id, bx, by));

        let spd = delta_spd
            .max(bolt.f("speed"))
            .max(bolt.f("hspeed").hypot(bolt.f("vspeed")))
            .max(20.0);
        let dist = (tx - bx).hypot(ty - by);
        let frames_to_hit = dist / spd.max(1.0);

        // Ch3 Rude Buster awards max +30 bonus when Z is pressed right before impact (~1-2 frames out)
        if self.buster_pressed_id != bolt.id && frames_to_hit <= 2.0 && !self.prev_keys.z {
            self.buster_pressed_id = bolt.id;
            if self.verbose {
                eprintln!(
                    "[f{:05}] RUDEBUSTER MAX PRESS id={} pos=({bx:.1},{by:.1}) target=({tx:.1},{ty:.1}) dist={dist:.1} spd={spd:.1} fth={frames_to_hit:.2}",
                    self.frame, bolt.id
                );
            }
            return Some(true);
        }
        Some(false)
    }

    fn get_bmenucoord(&self, vm: &Vm, bmenuno: i32, charturn: i32) -> i32 {
        if let Some(Value::Array(outer)) = vm.globals.get("bmenucoord") {
            let ob = outer.borrow();
            if let Some(Value::Array(inner)) = ob.get(bmenuno.max(0) as usize) {
                if let Some(v) = inner.borrow().get(charturn.max(0) as usize) {
                    return v.real().round() as i32;
                }
            }
        }
        0
    }

    fn drive_dodge(&mut self, vm: &Vm, _knight_list: &[InstInfo]) -> Keys {
        let mut k = Keys::default();
        let hearts = watch(
            vm,
            "obj_heart",
            &[
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "wspeed",
            ],
        );
        let Some(heart) = hearts.first() else {
            return k;
        };

        let hbl = heart.f("bbox_left");
        let hbt = heart.f("bbox_top");
        let hbr = heart.f("bbox_right") + 1.0;
        let hbb = heart.f("bbox_bottom") + 1.0;
        let hcx = 0.5 * (hbl + hbr);
        let hcy = 0.5 * (hbt + hbb);
        // Wall collision uses full 20x20 sprite (half=10), bullet collision uses 8x8 inner smallmask (half=4 + 1.5 margin)!
        let wall_hw = 0.5 * (hbr - hbl).max(16.0);
        let wall_hh = 0.5 * (hbb - hbt).max(16.0);
        let h_hw: f64 = 5.5;
        let h_hh: f64 = 5.5;
        let wspeed = heart.f("wspeed").max(4.0);

        // Arena bounds from obj_growtangle, falling back to obj_knight_split_growtangle* during Box Splitter!
        let boxes = watch(
            vm,
            "obj_growtangle",
            &[
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "image_angle",
            ],
        );
        let split_boxes = watch(
            vm,
            "obj_knight_split_growtangle",
            &[
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "image_angle",
            ],
        );
        let split_boxes_v = watch(
            vm,
            "obj_knight_split_growtangle_vertical",
            &[
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "image_angle",
            ],
        );
        let is_split_box = !split_boxes.is_empty() || !split_boxes_v.is_empty();

        let active_box = boxes
            .into_iter()
            .find(|b| b.f("x") > -5000.0 && b.f("bbox_right") > b.f("bbox_left") + 10.0)
            .or_else(|| split_boxes.into_iter().find(|b| b.f("x") > -5000.0))
            .or_else(|| split_boxes_v.into_iter().find(|b| b.f("x") > -5000.0));

        let (mut box_l, mut box_t, mut box_r, mut box_b) = if let Some(b) = active_box {
            (
                b.f("bbox_left") + 4.0 + wall_hw,
                b.f("bbox_top") + 4.0 + wall_hh,
                b.f("bbox_right") + 1.0 - 4.0 - wall_hw,
                b.f("bbox_bottom") + 1.0 - 4.0 - wall_hh,
            )
        } else {
            (hcx - 60.0, hcy - 60.0, hcx + 60.0, hcy + 60.0)
        };
        // Never let a stale/splitting box clamp the heart away from its true live position!
        if is_split_box {
            box_l = box_l.min(hcx - 30.0);
            box_r = box_r.max(hcx + 30.0);
            box_t = box_t.min(hcy - 30.0);
            box_b = box_b.max(hcy + 30.0);
        } else {
            box_l = box_l.min(hcx);
            box_r = box_r.max(hcx);
            box_t = box_t.min(hcy);
            box_b = box_b.max(hcy);
        }
        let box_cx = 0.5 * (box_l + box_r);
        let box_cy = 0.5 * (box_t + box_b);

        // Collect all live damaging bullets from obj_bulletparent
        let raw_bullets = watch(
            vm,
            "obj_bulletparent",
            &[
                "object_index",
                "x",
                "y",
                "bbox_left",
                "bbox_top",
                "bbox_right",
                "bbox_bottom",
                "hspeed",
                "vspeed",
                "image_angle",
                "active",
                "damage",
                "sprite_index",
            ],
        );

        let mut next_pos_map = HashMap::with_capacity(raw_bullets.len());
        let mut bullets = Vec::with_capacity(raw_bullets.len());
        for rb in raw_bullets {
            let spr = rb.i("sprite_index");
            let x = rb.f("x");
            let y = rb.f("y");
            next_pos_map.insert(rb.id, (x, y));
            if spr < 0 {
                continue;
            }
            let obj = rb.i("object_index");
            let name = self.obj_name(obj);
            let dmg = rb.f("damage");
            // Ignore non-damaging helpers and visual-only managers outside the box
            if name.contains("heart_follower")
                || name.contains("graze")
                || name.contains("split_growtangle")
                || name.ends_with("_attack")
                || name == "obj_knight_rotating_slash"
                || name == "obj_knight_tunnel_slasher"
                || name == "obj_knight_tunnel_slasher_2_revised"
                || name == "obj_knight_slasher"
                || name == "obj_dknight_slasher"
                || name == "obj_knight_swordfall"
                || (dmg <= 0.0
                    && !name.contains("slash")
                    && !name.contains("sword")
                    && !name.contains("cone"))
            {
                continue;
            }
            let bl = rb.f("bbox_left");
            let bt = rb.f("bbox_top");
            let br = rb.f("bbox_right") + 1.0;
            let bb = rb.f("bbox_bottom") + 1.0;
            // Skip faded-out zero-size slashes (e.g. finished obj_roaringknight_slash with image_yscale == 0)
            if name == "obj_roaringknight_slash" && (br - bl) <= 2.0 && (bb - bt) <= 2.0 {
                continue;
            }
            self.turn_bullet_types.insert(name.to_string());
            let (est_vx, est_vy) = self
                .prev_bullet_pos
                .get(&rb.id)
                .map(|&(px, py)| (x - px, y - py))
                .unwrap_or((0.0, 0.0));
            bullets.push(Bullet {
                obj,
                x,
                y,
                bl,
                bt,
                br,
                bb,
                vx: rb.f("hspeed"),
                vy: rb.f("vspeed"),
                angle: rb.f("image_angle"),
                active: rb.i("active") != 0,
                est_vx,
                est_vy,
            });
        }
        self.prev_bullet_pos = next_pos_map;

        // Detect active attack archetype from live bullets & managers for optimal positioning anchor
        let has_tracking_swords = bullets
            .iter()
            .any(|b| self.obj_name(b.obj).starts_with("obj_tracking_sword"));
        let has_pointing_stars = bullets
            .iter()
            .any(|b| self.obj_name(b.obj) == "obj_knight_pointing_star");
        let rot_slashers = watch(
            vm,
            "obj_knight_rotating_slash",
            &[
                "aim_x",
                "aim_y",
                "slash_number",
                "random_offset",
                "aim_direction",
                "timer",
            ],
        );
        let has_rot_slash = !rot_slashers.is_empty();
        // Inject exact telegraphed slash lines from obj_knight_rotating_slash BEFORE they spawn,
        // predicting angular rotation up to lock (timer == 1)!
        let slash_obj_id = self
            .knight_obj_names
            .iter()
            .find_map(|(&id, n)| (n == "obj_roaringknight_slash").then_some(id))
            .unwrap_or(0);
        if let Some(rs) = rot_slashers.first() {
            let adir = rs.f("aim_direction");
            let d_ang = self
                .prev_rot_aim_dir
                .map(|prev| {
                    let diff = adir - prev;
                    if diff.abs() < 25.0 { diff } else { 0.0 }
                })
                .unwrap_or(0.0);
            self.prev_rot_aim_dir = Some(adir);
            let n = rs.f("slash_number").round() as i32;
            let ax = rs.f("aim_x");
            let ay = rs.f("aim_y");
            let roff = rs.f("random_offset");
            let timer = rs.f("timer");
            let rem_rot = if timer > 1.0 {
                (timer - 1.0).min(14.0)
            } else {
                0.0
            };
            if n > 0 && n <= 12 && ax > 0.0 && ay > 0.0 {
                let step = 180.0 / f64::from(n);
                for a in 0..n {
                    let dir = step * f64::from(a) + roff + adir;
                    // Also push mid-sweep & predicted locked angle so we step out early!
                    for &ang in &[dir, dir + d_ang * (rem_rot * 0.5), dir + d_ang * rem_rot] {
                        bullets.push(Bullet {
                            obj: slash_obj_id,
                            x: ax,
                            y: ay,
                            bl: ax - 300.0,
                            bt: ay - 300.0,
                            br: ax + 300.0,
                            bb: ay + 300.0,
                            vx: 0.0,
                            vy: 0.0,
                            angle: ang,
                            active: true,
                            est_vx: 0.0,
                            est_vy: 0.0,
                        });
                    }
                }
            }
        } else {
            self.prev_rot_aim_dir = None;
        }
        let active_slash_center = rot_slashers
            .first()
            .map(|rs| (rs.f("aim_x"), rs.f("aim_y")))
            .filter(|&(x, y)| x > 0.0 && y > 0.0)
            .or_else(|| {
                bullets
                    .iter()
                    .find(|b| self.obj_name(b.obj) == "obj_roaringknight_slash")
                    .map(|b| (b.x, b.y))
            });

        if is_split_box {
            // Exact closed-form Box Splitter controller!
            // Heart uses 20x20 mask (half=10) & teeth are 24px apart (half=2.5), so 10+2.5=12.5 > 12:
            //   Phase A (fast tooth not yet at heart): snap onto a SLOW tooth's coordinate adjacent
            //     (±24px) to a FAST tooth so the fast tooth flies past +11.5px clear!
            //   Phase B (as soon as a fast tooth reaches within 6px of heart along travel axis):
            //     immediately slide 24px (5 frames!) directly onto that FAST tooth's now-empty lane!
            let mut fast_passed: Vec<f64> = Vec::new();
            let mut fast_coming: Vec<f64> = Vec::new();
            let mut slow_coming: Vec<f64> = Vec::new();
            let mut horiz_cnt = 0usize;
            let mut vert_cnt = 0usize;
            for b in &bullets {
                if self.obj_name(b.obj) != "obj_roaringknight_split_bullet" || !b.active {
                    continue;
                }
                let vx = b.eff_vx();
                let vy = b.eff_vy();
                if vx.abs() > vy.abs() + 0.5 {
                    horiz_cnt += 1;
                } else if vy.abs() > vx.abs() + 0.5 {
                    vert_cnt += 1;
                }
            }
            let is_vertical_split = horiz_cnt > vert_cnt;
            let mut has_teeth = false;

            for b in &bullets {
                if self.obj_name(b.obj) != "obj_roaringknight_split_bullet" || !b.active {
                    continue;
                }
                let vx = b.eff_vx();
                let vy = b.eff_vy();
                if is_vertical_split {
                    if vx.abs() < 0.5 {
                        continue;
                    }
                    let same_side =
                        (vx > 0.0 && hcx >= box_cx - 5.0) || (vx < 0.0 && hcx <= box_cx + 5.0);
                    if !same_side {
                        continue;
                    }
                    has_teeth = true;
                    let passed = (vx > 0.0 && b.x >= hcx - 6.0) || (vx < 0.0 && b.x <= hcx + 6.0);
                    if vx.abs() >= 5.0 {
                        if passed {
                            fast_passed.push(b.y);
                        } else {
                            fast_coming.push(b.y);
                        }
                    } else if !((vx > 0.0 && b.x > hcx + 16.0) || (vx < 0.0 && b.x < hcx - 16.0)) {
                        slow_coming.push(b.y);
                    }
                } else {
                    if vy.abs() < 0.5 {
                        continue;
                    }
                    let same_side = (vy > 0.0 && hcy >= 170.0) || (vy < 0.0 && hcy < 170.0);
                    if !same_side {
                        continue;
                    }
                    has_teeth = true;
                    let passed = (vy > 0.0 && b.y >= hcy - 6.0) || (vy < 0.0 && b.y <= hcy + 6.0);
                    if vy.abs() >= 5.0 {
                        if passed {
                            fast_passed.push(b.x);
                        } else {
                            fast_coming.push(b.x);
                        }
                    } else if !((vy > 0.0 && b.y > hcy + 16.0) || (vy < 0.0 && b.y < hcy - 16.0)) {
                        slow_coming.push(b.x);
                    }
                }
            }

            if has_teeth {
                let pick_split_lane = |cur: f64, lo: f64, hi: f64, def: f64| -> f64 {
                    if let Some(best_fast) = fast_passed
                        .iter()
                        .copied()
                        .filter(|&c| c >= lo && c <= hi)
                        .min_by(|a, b| (a - cur).abs().total_cmp(&(b - cur).abs()))
                    {
                        return best_fast;
                    }
                    let valid_slow: Vec<f64> = slow_coming
                        .iter()
                        .copied()
                        .filter(|&c| c >= lo && c <= hi)
                        .collect();
                    if let Some(adj) = valid_slow
                        .iter()
                        .copied()
                        .filter(|&s| fast_coming.iter().any(|&f| (s - f).abs() <= 28.0))
                        .min_by(|a, b| (a - cur).abs().total_cmp(&(b - cur).abs()))
                    {
                        return adj;
                    }
                    valid_slow
                        .into_iter()
                        .min_by(|a, b| (a - cur).abs().total_cmp(&(b - cur).abs()))
                        .unwrap_or(def)
                };

                if is_vertical_split {
                    let target_y = pick_split_lane(hcy, box_t + 6.0, box_b - 6.0, box_cy);
                    let dy = target_y - hcy;
                    if dy.abs() > 1.5 {
                        k.down = dy > 0.0;
                        k.up = dy < 0.0;
                        k.x = dy.abs() < 4.5;
                    }
                } else {
                    let target_x = pick_split_lane(hcx, box_l + 6.0, box_r - 6.0, box_cx);
                    let dx = target_x - hcx;
                    if dx.abs() > 1.5 {
                        k.right = dx > 0.0;
                        k.left = dx < 0.0;
                        k.x = dx.abs() < 4.5;
                    }
                }
                return k;
            }
        }

        let has_sword_tunnel = bullets.iter().any(|b| {
            let n = self.obj_name(b.obj);
            n == "obj_sword_tunnel_hitbox" || n == "obj_bullet_knight_tunnelslash"
        });

        let (anchor_x, anchor_y, anchor_w) = if has_sword_tunnel {
            // In Sword Tunnel, never fight against the curving corridor: hug dead-center of the gap!
            (box_cx, box_cy, 0.04)
        } else if has_tracking_swords {
            // Orbit around box center so tracking swords always lock behind us!
            let ang = f64::from(self.dodge_frames) * 0.14;
            let rx = ((box_r - box_l) * 0.36).min(42.0);
            let ry = ((box_b - box_t) * 0.36).min(42.0);
            (box_cx + ang.cos() * rx, box_cy + ang.sin() * ry, 0.55)
        } else if has_rot_slash {
            if let Some((sx, sy)) = active_slash_center {
                // Stay well away from the slash star center so angular gaps between rays are wide!
                let tx = if sx >= box_cx {
                    box_l + 20.0
                } else {
                    box_r - 20.0
                };
                let ty = if sy >= box_cy {
                    box_t + 20.0
                } else {
                    box_b - 20.0
                };
                (tx, ty, 0.7)
            } else {
                let ang = f64::from(self.dodge_frames) * 0.08 + 0.7;
                let rx = ((box_r - box_l) * 0.40).min(44.0);
                let ry = ((box_b - box_t) * 0.40).min(44.0);
                (box_cx + ang.cos() * rx, box_cy + ang.sin() * ry, 0.4)
            }
        } else if has_pointing_stars {
            // Stay near left-center lane so we weave vertically without backing into corners
            ((box_l + 30.0).min(box_cx), box_cy, 0.5)
        } else {
            (box_cx, box_cy, 0.25)
        };

        // Precompute bullet geometry & trig ONCE per frame and spatially cull far-away bullets!
        // Eliminates hundreds of thousands of HashMap lookups & sin_cos() calls on Star & Tunnel attacks.
        #[derive(Clone, Copy)]
        enum FastKind {
            TrackingSword,
            SwordTunnel,
            Slash { half_len: f64, half_thick: f64 },
            Box { half_w: f64, half_h: f64 },
        }
        #[derive(Clone, Copy)]
        struct FastBullet {
            kind: FastKind,
            x: f64,
            y: f64,
            vx: f64,
            vy: f64,
            sin: f64,
            cos: f64,
            lethal: bool,
        }
        let hr = h_hw.max(h_hh);
        let cull_pad = 38.0 + hr;
        let mut fast_bullets: Vec<FastBullet> = Vec::with_capacity(bullets.len());
        for b in &bullets {
            let vx = b.eff_vx();
            let vy = b.eff_vy();
            let name = self.obj_name(b.obj);
            if name.starts_with("obj_tracking_sword") {
                let (sin, cos) = b.angle.to_radians().sin_cos();
                let is_slash = name.contains("slash");
                let lethal = is_slash || b.est_vx.hypot(b.est_vy) <= 0.35;
                fast_bullets.push(FastBullet {
                    kind: FastKind::TrackingSword,
                    x: b.x,
                    y: b.y,
                    vx,
                    vy,
                    sin,
                    cos,
                    lethal,
                });
            } else if name == "obj_sword_tunnel_hitbox" {
                let (sin, cos) = b.angle.to_radians().sin_cos();
                fast_bullets.push(FastBullet {
                    kind: FastKind::SwordTunnel,
                    x: b.x,
                    y: b.y,
                    vx,
                    vy,
                    sin,
                    cos,
                    lethal: true,
                });
            } else if name == "obj_roaringknight_slash"
                || name == "obj_roaringknight_splitslash"
                || name.starts_with("obj_roaringknight_quickslash")
                || name == "obj_bullet_knight_slash"
                || name == "obj_bullet_knight_tunnelslash"
                || name == "obj_knight_pointing_cone"
                || name == "obj_knight_stream"
            {
                let (sin, cos) = b.angle.to_radians().sin_cos();
                let bw = (b.br - b.bl).abs();
                let bh = (b.bb - b.bt).abs();
                let half_len = (bw.hypot(bh) * 0.6).max(260.0);
                let half_thick = if name.contains("big") {
                    30.0
                } else if name == "obj_roaringknight_slash" {
                    25.0
                } else if name.contains("split") {
                    24.0
                } else if name.starts_with("obj_roaringknight_quickslash")
                    || name == "obj_bullet_knight_slash"
                {
                    22.0
                } else {
                    18.0
                };
                fast_bullets.push(FastBullet {
                    kind: FastKind::Slash {
                        half_len,
                        half_thick,
                    },
                    x: b.x,
                    y: b.y,
                    vx,
                    vy,
                    sin,
                    cos,
                    lethal: b.active,
                });
            } else {
                let half_w = ((b.br - b.bl) * 0.5).clamp(2.0, 220.0);
                let half_h = ((b.bb - b.bt) * 0.5).clamp(2.0, 220.0);
                let cx0 = 0.5 * (b.bl + b.br);
                let cy0 = 0.5 * (b.bt + b.bb);
                let cx14 = cx0 + vx * 14.0;
                let cy14 = cy0 + vy * 14.0;
                let min_x = cx0.min(cx14) - half_w;
                let max_x = cx0.max(cx14) + half_w;
                let min_y = cy0.min(cy14) - half_h;
                let max_y = cy0.max(cy14) + half_h;
                if max_x < box_l - cull_pad
                    || min_x > box_r + cull_pad
                    || max_y < box_t - cull_pad
                    || min_y > box_b + cull_pad
                {
                    continue;
                }
                fast_bullets.push(FastBullet {
                    kind: FastKind::Box { half_w, half_h },
                    x: cx0,
                    y: cy0,
                    vx,
                    vy,
                    sin: 0.0,
                    cos: 1.0,
                    lethal: b.active,
                });
            }
        }

        #[inline(always)]
        fn fast_clearance(
            b: &FastBullet,
            px: f64,
            py: f64,
            h_hw: f64,
            h_hh: f64,
            hr: f64,
            tf: f64,
        ) -> (f64, bool) {
            let bx = b.x + b.vx * tf;
            let by = b.y + b.vy * tf;
            match b.kind {
                FastKind::TrackingSword => {
                    let rx = px - bx;
                    let ry = py - by;
                    let along = rx * b.cos - ry * b.sin;
                    let perp = (rx * b.sin + ry * b.cos).abs();
                    let d_along = if along < -20.0 {
                        -20.0 - along
                    } else if along > 900.0 {
                        along - 900.0
                    } else {
                        0.0
                    };
                    let d_perp = perp - 22.0 - hr;
                    let d = if d_along > 0.0 && d_perp > 0.0 {
                        d_along.hypot(d_perp)
                    } else {
                        d_along.max(d_perp)
                    };
                    (d, b.lethal)
                }
                FastKind::SwordTunnel => {
                    let rx = px - bx;
                    let ry = py - by;
                    let along = rx * b.cos - ry * b.sin;
                    let perp = (rx * b.sin + ry * b.cos).abs();
                    let d_along = if along < -8.0 { -8.0 - along } else { 0.0 };
                    let d_perp = perp - 14.5 - hr;
                    let d = if d_along > 0.0 && d_perp > 0.0 {
                        d_along.hypot(d_perp)
                    } else {
                        d_along.max(d_perp)
                    };
                    (d, true)
                }
                FastKind::Slash {
                    half_len,
                    half_thick,
                } => {
                    let rx = px - bx;
                    let ry = py - by;
                    let along = rx * b.cos - ry * b.sin;
                    let perp = (rx * b.sin + ry * b.cos).abs();
                    let d_along = (along.abs() - half_len).max(0.0);
                    let d_perp = perp - half_thick - hr;
                    let d = if d_along > 0.0 && d_perp > 0.0 {
                        d_along.hypot(d_perp)
                    } else {
                        d_along.max(d_perp)
                    };
                    (d, b.lethal)
                }
                FastKind::Box { half_w, half_h } => {
                    let dx = (px - bx).abs() - (half_w + h_hw);
                    let dy = (py - by).abs() - (half_h + h_hh);
                    let d = if dx > 0.0 && dy > 0.0 {
                        dx.hypot(dy)
                    } else {
                        dx.max(dy)
                    };
                    (d, b.lethal)
                }
            }
        }

        // 2-stage lookahead: pick best initial action (dx1, dy1, slow1) over 14-frame horizon,
        // allowing a direction change (dx2, dy2) after frame 3 so we never corner ourselves!
        let dirs: [(i32, i32); 9] = [
            (0, 0),
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ];

        let steer_until = if has_sword_tunnel { 12 } else { 9 };
        let min_c_weight = if has_sword_tunnel { 140.0 } else { 80.0 };
        let mut best_score = f64::NEG_INFINITY;
        let mut best_move = (0i32, 0i32, false);

        for &(dx1, dy1) in &dirs {
            for &slow1 in &[false, true] {
                if dx1 == 0 && dy1 == 0 && slow1 {
                    continue;
                }
                let spd1 = if slow1 { wspeed * 0.5 } else { wspeed };
                let sx1 = f64::from(dx1) * spd1;
                let sy1 = f64::from(dy1) * spd1;

                // Simulate first 3 frames with action 1
                let mut px1 = hcx;
                let mut py1 = hcy;
                let mut min_c1 = f64::INFINITY;
                let mut danger1 = 0.0;
                for t in 1..=3 {
                    px1 = (px1 + sx1).clamp(box_l, box_r);
                    py1 = (py1 + sy1).clamp(box_t, box_b);
                    let tf = f64::from(t);
                    let w = 1.6 / (0.5 + tf * 0.35);
                    for b in &fast_bullets {
                        let (d, lethal) = fast_clearance(b, px1, py1, h_hw, h_hh, hr, tf);
                        if lethal && d < min_c1 {
                            min_c1 = d;
                        }
                        if d < 28.0 {
                            let pen = 28.0 - d;
                            if lethal && d <= 0.0 {
                                danger1 += w * (120_000.0 + (-d) * 3000.0);
                            } else if lethal && d <= 2.5 {
                                danger1 += w * (2.5 - d) * 350.0 + w * pen * pen * 1.4;
                            } else if !lethal && d <= 0.0 {
                                danger1 += w * (400.0 + pen * 40.0);
                            } else {
                                danger1 += w * pen * pen * if lethal { 1.2 } else { 0.2 };
                            }
                        }
                    }
                }

                // Best continuation (dx2, dy2) for frames 4..=14
                let mut best_cont = f64::NEG_INFINITY;
                for &(dx2, dy2) in &dirs {
                    let sx2 = f64::from(dx2) * wspeed;
                    let sy2 = f64::from(dy2) * wspeed;
                    let mut px = px1;
                    let mut py = py1;
                    let mut min_c = min_c1;
                    let mut danger = danger1;
                    for t in 4..=14 {
                        if t <= steer_until {
                            px = (px + sx2).clamp(box_l, box_r);
                            py = (py + sy2).clamp(box_t, box_b);
                        }
                        let tf = f64::from(t);
                        let w = 1.0 / (0.6 + tf * 0.35);
                        for b in &fast_bullets {
                            let (d, lethal) = fast_clearance(b, px, py, h_hw, h_hh, hr, tf);
                            if lethal && d < min_c {
                                min_c = d;
                            }
                            if d < 26.0 {
                                let pen = 26.0 - d;
                                if lethal && d <= 0.0 {
                                    danger += w * (70_000.0 + (-d) * 1800.0);
                                } else if lethal && d <= 2.5 {
                                    danger += w * (2.5 - d) * 200.0 + w * pen * pen * 0.9;
                                } else if !lethal && d <= 0.0 {
                                    danger += w * (250.0 + pen * 25.0);
                                } else {
                                    danger += w * pen * pen * if lethal { 0.85 } else { 0.12 };
                                }
                            }
                        }
                    }
                    let wall_margin = (px - box_l).min(box_r - px).min(py - box_t).min(box_b - py);
                    let wall_pen = if wall_margin < 16.0 {
                        (16.0 - wall_margin) * 10.0
                    } else {
                        0.0
                    };
                    let anchor_dist = (px - anchor_x).hypot(py - anchor_y);
                    let sc =
                        min_c.min(45.0) * min_c_weight - danger - wall_pen - anchor_dist * anchor_w;
                    if sc > best_cont {
                        best_cont = sc;
                    }
                }

                let smooth_bonus = if (dx1, dy1) == self.last_dir {
                    2.0
                } else {
                    0.0
                };
                let score = best_cont + smooth_bonus;
                if score > best_score {
                    best_score = score;
                    best_move = (dx1, dy1, slow1);
                }
            }
        }

        let (dx, dy, slow) = best_move;
        self.last_dir = (dx, dy);
        k.left = dx < 0;
        k.right = dx > 0;
        k.up = dy < 0;
        k.down = dy > 0;
        k.x = slow;
        k
    }

    #[allow(dead_code)]
    fn bullet_clearance(
        &self,
        b: &Bullet,
        px: f64,
        py: f64,
        h_hw: f64,
        h_hh: f64,
        tf: f64,
    ) -> (f64, bool) {
        let vx = b.eff_vx();
        let vy = b.eff_vy();
        let name = self.obj_name(b.obj);
        let hr = h_hw.max(h_hh);

        // Tracking swords & their slashes: forward ray along (cos(ang), -sin(ang))!
        if name.starts_with("obj_tracking_sword") {
            let bx = b.x + vx * tf;
            let by = b.y + vy * tf;
            let (sin, cos) = b.angle.to_radians().sin_cos();
            let rx = px - bx;
            let ry = py - by;
            let along = rx * cos - ry * sin;
            let perp = (rx * sin + ry * cos).abs();
            let is_slash = name.contains("slash");
            let is_locked = is_slash || b.est_vx.hypot(b.est_vy) <= 0.35;
            let half_thick = if is_slash { 20.0 } else { 22.0 };
            let d_along = if along < -20.0 {
                -20.0 - along
            } else if along > 900.0 {
                along - 900.0
            } else {
                0.0
            };
            let d_perp = perp - half_thick - hr;
            let d = if d_along > 0.0 && d_perp > 0.0 {
                d_along.hypot(d_perp)
            } else {
                d_along.max(d_perp)
            };
            return (d, is_locked);
        }

        // Sword tunnel wall hitboxes: thin lethal ray starting at (b.x, b.y) pointing along (cos(ang), -sin(ang))!
        if name == "obj_sword_tunnel_hitbox" {
            let bx = b.x + vx * tf;
            let by = b.y + vy * tf;
            let (sin, cos) = b.angle.to_radians().sin_cos();
            let rx = px - bx;
            let ry = py - by;
            let along = rx * cos - ry * sin;
            let perp = (rx * sin + ry * cos).abs();
            let d_along = if along < -3.0 { -3.0 - along } else { 0.0 };
            let d_perp = perp - 11.0 - hr;
            let d = if d_along > 0.0 && d_perp > 0.0 {
                d_along.hypot(d_perp)
            } else {
                d_along.max(d_perp)
            };
            return (d, true);
        }

        // Other Knight slashes / beams / cones: long rotated strip along image_angle
        if name == "obj_roaringknight_slash"
            || name == "obj_roaringknight_splitslash"
            || name.starts_with("obj_roaringknight_quickslash")
            || name == "obj_bullet_knight_slash"
            || name == "obj_bullet_knight_tunnelslash"
            || name == "obj_knight_pointing_cone"
            || name == "obj_knight_stream"
        {
            let bx = b.x + vx * tf;
            let by = b.y + vy * tf;
            let (sin, cos) = b.angle.to_radians().sin_cos();
            let rx = px - bx;
            let ry = py - by;
            let along = rx * cos - ry * sin;
            let perp = (rx * sin + ry * cos).abs();
            let bw = (b.br - b.bl).abs();
            let bh = (b.bb - b.bt).abs();
            let half_len = (bw.hypot(bh) * 0.6).max(260.0);
            let half_thick = if name.contains("big") {
                28.0
            } else if name.contains("split") {
                20.0
            } else if name == "obj_roaringknight_slash" {
                21.0
            } else {
                16.0
            };
            let d_along = (along.abs() - half_len).max(0.0);
            let d_perp = perp - half_thick - hr;
            let raw = if d_along > 0.0 && d_perp > 0.0 {
                d_along.hypot(d_perp)
            } else {
                d_along.max(d_perp)
            };
            // Always treat telegraphed slashes (even while active==0) as lethal so we step out BEFORE they fire!
            return (raw, true);
        }

        // Box Splitter teeth (obj_roaringknight_split_bullet): heart uses full 20x20 mask (half=10)
        // during Box Splitter, so use true half-size 10.0 without stretching ahead (Phase A waits
        // safely in a slow tooth's lane while fast teeth zip past ±24px away, then Phase B hops 24px!).
        if name == "obj_roaringknight_split_bullet" {
            let vel_mul = 1.12;
            let bl = b.bl + vx * vel_mul * tf;
            let br = b.br + vx * vel_mul * tf;
            let bt = b.bt + vy * vel_mul * tf;
            let bb = b.bb + vy * vel_mul * tf;
            let bcx = 0.5 * (bl + br);
            let bcy = 0.5 * (bt + bb);
            let b_hw = 0.5 * (br - bl).max(2.0) + 0.5;
            let b_hh = 0.5 * (bb - bt).max(2.0) + 1.5;
            let dx = (px - bcx).abs() - (b_hw + 9.5);
            let dy = (py - bcy).abs() - (b_hh + 9.5);
            let dist = if dx > 0.0 && dy > 0.0 {
                dx.hypot(dy)
            } else {
                dx.max(dy)
            };
            return (dist, b.active);
        }

        // Standard moving bullet: shift bbox by velocity * t (pointing_star expands as it flies!)
        let growth = if name == "obj_knight_pointing_star" {
            0.55 * tf + 5.0
        } else {
            2.0
        };
        let bl = b.bl + vx * tf;
        let br = b.br + vx * tf;
        let bt = b.bt + vy * tf;
        let bb = b.bb + vy * tf;
        let bcx = 0.5 * (bl + br);
        let bcy = 0.5 * (bt + bb);
        let b_hw = 0.5 * (br - bl).max(2.0) + growth;
        let b_hh = 0.5 * (bb - bt).max(2.0) + growth;
        let dx = (px - bcx).abs() - (b_hw + h_hw);
        let dy = (py - bcy).abs() - (b_hh + h_hh);
        let dist = if dx > 0.0 && dy > 0.0 {
            dx.hypot(dy)
        } else {
            dx.max(dy)
        };
        (if b.active { dist } else { dist + 3.0 }, b.active)
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("knight_tas: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut headless = false;
    let mut profile = false;
    let mut max_frames: Option<u64> = None;
    let mut slot = 0i32;
    let mut dump_hits: Option<PathBuf> = None;
    let mut data_path: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--headless" => headless = true,
            "--profile" => profile = true,
            "--max-frames" => {
                max_frames = args.next().and_then(|s| s.parse().ok());
            }
            "--slot" => {
                slot = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--dump-hits" => {
                dump_hits = args.next().map(PathBuf::from);
            }
            _ => data_path = Some(PathBuf::from(arg)),
        }
    }
    if profile {
        gmvm::profile::set_enabled(true);
    }

    let path = data_path.unwrap_or_else(|| PathBuf::from("DELTARUNE/chapter3_windows/data.win"));
    let bytes = std::fs::read(&path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    let mut vm = Vm::read_game(&bytes)?;
    vm.set_game_directory(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf(),
    );

    let mut tas = KnightTas::new(slot, true, dump_hits);
    tas.load_object_names(&bytes);

    let res = if headless {
        run_headless(vm, tas, max_frames.unwrap_or(9000))
    } else {
        run_windowed(vm, tas, max_frames)
    };
    if profile {
        eprintln!("{}", gmvm::profile::report());
    }
    res
}

fn tick_with_knight_draw_guard(vm: &mut Vm) -> Result<bool> {
    static CIRCLE_SKIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    match vm.tick() {
        Ok(()) => {
            gmvm::profile::count_frame();
            Ok(true)
        }
        Err(err) => {
            let msg = err.to_string();
            // Known GMS2/gmvm race at end of Turn 5 (obj_knight_circle fades over 10f after
            // obj_growtangle destroys in 6f; Step already completed and draw_frame resets targets next tick).
            if msg.contains("obj_knight_circle_Draw_0") && msg.contains("selector 1517") {
                let n = CIRCLE_SKIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if n <= 3 || n % 100 == 0 {
                    eprintln!("[draw-guard] skipped obj_knight_circle_Draw_0 (#{n})");
                }
                Ok(false)
            } else {
                Err(err)
            }
        }
    }
}

fn run_headless(mut vm: Vm, mut tas: KnightTas, max_frames: u64) -> Result<()> {
    vm.start_game()?;
    for _ in 0..max_frames {
        if vm.ended() {
            break;
        }
        tas.step(&mut vm);
        let _ = tick_with_knight_draw_guard(&mut vm)?;
        if tas.battle_won && tas.ow_frames > 120 {
            break;
        }
    }
    eprintln!(
        "HEADLESS SUMMARY: frames={} seen_battle={} won={} hits_taken={} loc={}",
        tas.frame,
        tas.seen_knight_battle,
        tas.battle_won,
        tas.hits_taken,
        vm.game_location()
    );
    Ok(())
}

#[cfg(not(feature = "window"))]
fn run_windowed(_vm: Vm, _tas: KnightTas, _max_frames: Option<u64>) -> Result<()> {
    Err(Error::new(
        "build with --features window to run in display mode (or pass --headless)",
    ))
}

#[cfg(feature = "window")]
fn run_windowed(mut vm: Vm, mut tas: KnightTas, max_frames: Option<u64>) -> Result<()> {
    use sdl2::event::Event;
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

    let audio = match open_audio(&sdl, vm.audio_output()) {
        Ok(device) => {
            vm.use_audio_device_clock();
            Some(device)
        }
        Err(error) => {
            eprintln!("knight_tas: audio unavailable ({error})");
            None
        }
    };

    vm.start_game()?;
    let (init_w, init_h) = scaled_window_size(&vm, desktop);
    let window = video
        .window(
            "DELTARUNE Ch3 - Roaring Knight No-Hit TAS",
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
                "knight_tas: wgpu GPU accelerated ({})",
                presenter.adapter_name()
            );
            Some(presenter)
        }
        Err(err) => {
            eprintln!("knight_tas: wgpu unavailable ({err}), falling back to SDL2");
            None
        }
    };
    #[cfg(not(feature = "gpu"))]
    let mut gpu: Option<()> = None;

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
                        Event::KeyDown {
                            keycode: Some(sdl2::keyboard::Keycode::Escape),
                            ..
                        } => return Ok(()),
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
                        _ => {}
                    }
                }
                tas.step(&mut vm);
                let tick_now = Instant::now();
                let delta_us = last_tick.map_or_else(
                    || 1_000_000.0 / vm.frame_rate().max(1.0),
                    |prev| tick_now.saturating_duration_since(prev).as_secs_f64() * 1_000_000.0,
                );
                last_tick = Some(tick_now);
                vm.set_delta_time_us(delta_us);
                let frame_ok = tick_with_knight_draw_guard(&mut vm)?;
                let (dw, dh) = window.drawable_size();
                gpu.resize(dw, dh);
                if frame_ok {
                    if let Some(frame) = vm.frame() {
                        let (fw, fh) = frame.dimensions();
                        gpu.present(frame.pixels(), fw, fh)?;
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
                    keycode: Some(sdl2::keyboard::Keycode::Escape),
                    ..
                } => return Ok(()),
                _ => {}
            }
        }
        tas.step(&mut vm);
        let tick_now = Instant::now();
        let delta_us = last_tick.map_or_else(
            || 1_000_000.0 / vm.frame_rate().max(1.0),
            |prev| tick_now.saturating_duration_since(prev).as_secs_f64() * 1_000_000.0,
        );
        last_tick = Some(tick_now);
        vm.set_delta_time_us(delta_us);
        let frame_ok = tick_with_knight_draw_guard(&mut vm)?;
        if frame_ok {
            if let Some(frame) = vm.frame() {
                let size = frame.dimensions();
                if size != current_size {
                    current_size = size;
                    renderer
                        .set_logical_size(size.0, size.1)
                        .map_err(|e| Error::new(e.to_string()))?;
                    texture = Some(
                        textures
                            .create_texture_streaming(PixelFormatEnum::RGBA32, size.0, size.1)
                            .map_err(|e| Error::new(e.to_string()))?,
                    );
                }
                let texture = texture.as_mut().unwrap();
                texture
                    .update(None, frame.pixels(), size.0 as usize * 4)
                    .map_err(|e| Error::new(e.to_string()))?;
                renderer.set_draw_color(sdl2::pixels::Color::RGB(0, 0, 0));
                renderer.clear();
                renderer.copy(texture, None, None).map_err(Error::new)?;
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
struct DeviceMixer {
    source: gmvm::AudioOutput,
    rate: u32,
}

#[cfg(feature = "window")]
impl sdl2::audio::AudioCallback for DeviceMixer {
    type Channel = f32;
    fn callback(&mut self, samples: &mut [f32]) {
        self.source.render(self.rate, samples);
    }
}

#[cfg(feature = "window")]
fn open_audio(
    sdl: &sdl2::Sdl,
    source: gmvm::AudioOutput,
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
