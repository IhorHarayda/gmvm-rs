#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::archive::Archive;
use crate::bytecode::{Instruction, Opcode};
use crate::value::FxHashMap;
use crate::{Error, Result};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug)]
pub struct GameInfo {
    pub name: Arc<str>,
    pub display_name: Arc<str>,
    pub bytecode: u8,
    pub header_version: [u32; 4],
    pub version: [u32; 4],
    pub width: u32,
    pub height: u32,
    pub last_instance: u32,
    pub room_order: Vec<i32>,
    pub fps: f64,
    pub game_id: u32,
}

impl GameInfo {
    #[inline(always)]
    pub fn legacy_scripts(&self) -> bool {
        self.version < [2, 3, 0, 0]
    }
}

#[derive(Debug)]
pub struct Code {
    pub name: Arc<str>,
    pub locals: u16,
    pub arguments: u16,
    pub offset: usize,
    pub byte_len: usize,
    pub(crate) body: usize,
    pub(crate) entry: usize,
    pub(crate) fast_locals: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArgKind {
    None,
    Array,
    Count,
    Index(u16),
}

impl ArgKind {
    pub(crate) fn from_name(name: &str) -> Self {
        match name {
            "argument" | "arguments" => Self::Array,
            "argument_count" => Self::Count,
            _ => name
                .strip_prefix("argument")
                .and_then(|s| s.parse::<u16>().ok())
                .map(Self::Index)
                .unwrap_or(Self::None),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstField {
    Id,
    ObjectIndex,
    InstanceCount,
    X,
    Y,
    XStart,
    YStart,
    XPrevious,
    YPrevious,
    HSpeed,
    VSpeed,
    Speed,
    Direction,
    Friction,
    Gravity,
    GravityDirection,
    SpriteIndex,
    MaskIndex,
    ImageIndex,
    ImageSpeed,
    ImageXScale,
    ImageYScale,
    ImageAngle,
    ImageAlpha,
    ImageBlend,
    Depth,
    Layer,
    Visible,
    Solid,
    Persistent,
    Alarm,
    SpriteWidth,
    SpriteHeight,
    SpriteXOffset,
    SpriteYOffset,
    ImageNumber,
    BBoxLeft,
    BBoxTop,
    BBoxRight,
    BBoxBottom,
    PathIndex,
    PathPosition,
    PathPositionPrevious,
    PathSpeed,
    PathScale,
    PathOrientation,
    PathEndAction,
    TimelineIndex,
    TimelinePosition,
    TimelineSpeed,
    TimelineRunning,
    TimelineLoop,
    InSequence,
    SequenceInstance,
    DrawnBySequence,
}

impl InstField {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        use InstField::*;
        Some(match name {
            "id" => Id,
            "object_index" => ObjectIndex,
            "instance_count" => InstanceCount,
            "x" => X,
            "y" => Y,
            "xstart" => XStart,
            "ystart" => YStart,
            "xprevious" => XPrevious,
            "yprevious" => YPrevious,
            "hspeed" => HSpeed,
            "vspeed" => VSpeed,
            "speed" => Speed,
            "direction" => Direction,
            "friction" => Friction,
            "gravity" => Gravity,
            "gravity_direction" => GravityDirection,
            "sprite_index" => SpriteIndex,
            "mask_index" => MaskIndex,
            "image_index" => ImageIndex,
            "image_speed" => ImageSpeed,
            "image_xscale" => ImageXScale,
            "image_yscale" => ImageYScale,
            "image_angle" => ImageAngle,
            "image_alpha" => ImageAlpha,
            "image_blend" => ImageBlend,
            "depth" => Depth,
            "layer" => Layer,
            "visible" => Visible,
            "solid" => Solid,
            "persistent" => Persistent,
            "alarm" => Alarm,
            "sprite_width" => SpriteWidth,
            "sprite_height" => SpriteHeight,
            "sprite_xoffset" => SpriteXOffset,
            "sprite_yoffset" => SpriteYOffset,
            "image_number" => ImageNumber,
            "bbox_left" => BBoxLeft,
            "bbox_top" => BBoxTop,
            "bbox_right" => BBoxRight,
            "bbox_bottom" => BBoxBottom,
            "path_index" => PathIndex,
            "path_position" => PathPosition,
            "path_positionprevious" => PathPositionPrevious,
            "path_speed" => PathSpeed,
            "path_scale" => PathScale,
            "path_orientation" => PathOrientation,
            "path_endaction" => PathEndAction,
            "timeline_index" => TimelineIndex,
            "timeline_position" => TimelinePosition,
            "timeline_speed" => TimelineSpeed,
            "timeline_running" => TimelineRunning,
            "timeline_loop" => TimelineLoop,
            "in_sequence" => InSequence,
            "sequence_instance" => SequenceInstance,
            "drawn_by_sequence" => DrawnBySequence,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinVar {
    Room,
    RoomFirst,
    RoomLast,
    RoomWidth,
    RoomHeight,
    RoomSpeed,
    RoomCaption,
    RoomPersistent,
    Fps,
    FpsReal,
    DeltaTime,
    CurrentTime,
    CurrentYear,
    CurrentMonth,
    CurrentDay,
    CurrentWeekday,
    CurrentHour,
    CurrentMinute,
    CurrentSecond,
    InstanceCount,
    InstanceId,
    KeyboardLastKey,
    KeyboardKey,
    KeyboardLastChar,
    KeyboardString,
    MouseX,
    MouseY,
    MouseButton,
    MouseLastButton,
    OsType,
    OsBrowser,
    OsDevice,
    OsVersion,
    BrowserNotABrowser,
    PointerNull,
    PointerInvalid,
    ApplicationSurface,
    AudioBusMain,
    WorkingDirectory,
    ProgramDirectory,
    TempDirectory,
    GameSaveId,
    GameDisplayName,
    GameProjectName,
    GameId,
    EventType,
    EventNumber,
    EventObject,
    EventAction,
    ViewEnabled,
    ViewVisible,
    ViewXView,
    ViewYView,
    ViewWView,
    ViewHView,
    ViewXPort,
    ViewYPort,
    ViewWPort,
    ViewHPort,
    ViewCamera,
    ViewCurrent,
    ViewSurfaceId,
    BackgroundColor,
    BackgroundShowColor,
    Score,
    Lives,
    Health,
    DebugMode,
    DisplayAA,
    AsyncLoad,
    Undefined,
}

impl BuiltinVar {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        use BuiltinVar::*;
        Some(match name {
            "room" => Room,
            "room_first" => RoomFirst,
            "room_last" => RoomLast,
            "room_width" => RoomWidth,
            "room_height" => RoomHeight,
            "room_speed" => RoomSpeed,
            "room_caption" => RoomCaption,
            "room_persistent" => RoomPersistent,
            "fps" => Fps,
            "fps_real" => FpsReal,
            "delta_time" => DeltaTime,
            "current_time" => CurrentTime,
            "current_year" => CurrentYear,
            "current_month" => CurrentMonth,
            "current_day" => CurrentDay,
            "current_weekday" => CurrentWeekday,
            "current_hour" => CurrentHour,
            "current_minute" => CurrentMinute,
            "current_second" => CurrentSecond,
            "instance_count" => InstanceCount,
            "instance_id" => InstanceId,
            "keyboard_lastkey" => KeyboardLastKey,
            "keyboard_key" => KeyboardKey,
            "keyboard_lastchar" => KeyboardLastChar,
            "keyboard_string" => KeyboardString,
            "mouse_x" => MouseX,
            "mouse_y" => MouseY,
            "mouse_button" => MouseButton,
            "mouse_lastbutton" => MouseLastButton,
            "os_type" => OsType,
            "os_browser" => OsBrowser,
            "os_device" => OsDevice,
            "os_version" => OsVersion,
            "browser_not_a_browser" => BrowserNotABrowser,
            "pointer_null" => PointerNull,
            "pointer_invalid" => PointerInvalid,
            "application_surface" => ApplicationSurface,
            "audio_bus_main" => AudioBusMain,
            "working_directory" => WorkingDirectory,
            "program_directory" => ProgramDirectory,
            "temp_directory" => TempDirectory,
            "game_save_id" => GameSaveId,
            "game_display_name" => GameDisplayName,
            "game_project_name" => GameProjectName,
            "game_id" => GameId,
            "event_type" => EventType,
            "event_number" => EventNumber,
            "event_object" => EventObject,
            "event_action" => EventAction,
            "view_enabled" => ViewEnabled,
            "view_visible" => ViewVisible,
            "view_xview" => ViewXView,
            "view_yview" => ViewYView,
            "view_wview" => ViewWView,
            "view_hview" => ViewHView,
            "view_xport" => ViewXPort,
            "view_yport" => ViewYPort,
            "view_wport" => ViewWPort,
            "view_hport" => ViewHPort,
            "view_camera" => ViewCamera,
            "view_current" => ViewCurrent,
            "view_surface_id" => ViewSurfaceId,
            "background_color" => BackgroundColor,
            "background_showcolor" => BackgroundShowColor,
            "score" => Score,
            "lives" => Lives,
            "health" => Health,
            "debug_mode" => DebugMode,
            "display_aa" => DisplayAA,
            "async_load" => AsyncLoad,
            "undefined" => Undefined,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallTarget {
    Code(usize),
    Builtin,
}

#[derive(Clone, Debug)]
pub(crate) struct Symbol {
    pub name: Arc<str>,
    pub scope: Option<i32>,
    pub arg_kind: ArgKind,
    pub inst_field: Option<InstField>,
    pub builtin_var: Option<BuiltinVar>,
    pub call_target: CallTarget,
}

pub(crate) struct Body {
    pub instructions: Vec<Instruction>,
}

pub struct Program {
    pub info: GameInfo,
    pub codes: Vec<Code>,
    pub chunks: BTreeMap<[u8; 4], usize>,
    pub(crate) strings: Vec<Arc<str>>,
    pub(crate) bodies: Vec<Body>,
    pub(crate) symbols: Vec<Symbol>,
    pub(crate) initializers: Vec<usize>,
    pub(crate) scripts: Vec<Option<usize>>,
    pub(crate) names: FxHashMap<Arc<str>, usize>,
}

impl Program {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        Self::parse(&Archive::parse(bytes)?)
    }

    pub(crate) fn parse(archive: &Archive<'_>) -> Result<Self> {
        let info = read_info(archive)?;
        let chunks = archive
            .chunks()
            .map(|(tag, length)| (*tag, length))
            .collect();
        let strings = archive
            .list(b"STRG")?
            .into_iter()
            .map(|pointer| archive.string_record(pointer))
            .collect::<Result<Vec<_>>>()?;
        let mut reader = archive.open(b"CODE").map_err(|_| {
            Error::new("archive has no CODE chunk (native YYC or non-game archive)")
        })?;
        if reader.remaining() == 0 {
            return Err(Error::new("empty CODE chunk (native YYC)"));
        }
        let code_pointers = reader.pointers()?;
        let legacy = info.bytecode <= 14;
        let mut codes = Vec::with_capacity(code_pointers.len());
        let mut bodies: Vec<Body> = Vec::with_capacity(code_pointers.len());
        let mut bodies_by_address: FxHashMap<usize, (usize, usize)> = FxHashMap::default();
        let mut instruction_addresses: FxHashMap<usize, (usize, usize)> = FxHashMap::default();
        let mut names: FxHashMap<Arc<str>, usize> = FxHashMap::default();
        names.reserve(code_pointers.len() * 2);

        for pointer in code_pointers {
            reader = archive.at(b"CODE", pointer)?;
            let name = archive.string(reader.pointer()?)?;
            let byte_len = reader.uint()? as usize;
            let (locals, arguments, address, offset) = if legacy {
                (0, 0, reader.position(), 0)
            } else {
                let locals = reader.half()?;
                let arguments = reader.half()? & 0x7fff;
                let base = reader.position();
                let address = base
                    .checked_add_signed(reader.int()? as isize)
                    .ok_or_else(|| Error::new(format!("invalid CODE address for {name}")))?;
                let offset = reader.pointer()?;
                (locals, arguments, address, offset)
            };

            let (body, length) = if let Some(&(body, length)) =
                bodies_by_address.get(&address).filter(|_| byte_len != 0)
            {
                (body, length)
            } else {
                let mut stream = archive.at(b"CODE", address)?.bounded(byte_len)?;
                let mut instructions = Vec::with_capacity(byte_len / 6);
                let body = bodies.len();
                while stream.remaining() > 0 {
                    let instruction = Instruction::read(&mut stream, legacy)
                        .map_err(|error| error.context(&name))?;
                    if instruction_addresses
                        .insert(instruction.address, (body, instructions.len()))
                        .is_some()
                    {
                        return Err(Error::new(format!(
                            "overlapping CODE instructions in {name}"
                        )));
                    }
                    instructions.push(instruction);
                }
                let end = address + byte_len;
                for index in 0..instructions.len() {
                    if let Some(target) = instructions[index].target {
                        instructions[index].target = Some(
                            offset_to_index(&instructions, target, end)
                                .map_err(|error| error.context(&name))?,
                        );
                    }
                }
                bodies.push(Body { instructions });
                if byte_len != 0 {
                    bodies_by_address.insert(address, (body, byte_len));
                }
                (body, byte_len)
            };
            let site = address
                .checked_add(offset)
                .ok_or_else(|| Error::new("invalid CODE entry offset"))?;
            let entry = offset_to_index(&bodies[body].instructions, site, address + length)
                .map_err(|error| error.context(&name))?;
            names.insert(name.clone(), codes.len());
            if let Some(short) = name.strip_prefix("gml_Script_") {
                names.entry(Arc::from(short)).or_insert(codes.len());
            }
            codes.push(Code {
                name,
                locals,
                arguments,
                offset,
                byte_len,
                body,
                entry,
                fast_locals: 0,
            });
        }

        let mut program = Self {
            info,
            chunks,
            strings,
            codes,
            bodies,
            symbols: Vec::new(),
            initializers: Vec::new(),
            scripts: Vec::new(),
            names,
        };
        program.read_symbols(archive, &instruction_addresses)?;
        program.read_scripts(archive)?;
        program.resolve_targets_and_locals();
        Ok(program)
    }

    pub fn script_count(&self) -> usize {
        self.scripts.len()
    }

    #[inline]
    pub fn code_id(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }

    pub fn instructions(&self, code: usize) -> Option<&[Instruction]> {
        let code = self.codes.get(code)?;
        Some(&self.bodies[code.body].instructions[code.entry..])
    }

    pub fn symbol_name(&self, instruction: &Instruction) -> Option<&str> {
        instruction.symbol.map(|id| self.symbols[id].name.as_ref())
    }

    fn resolve_targets_and_locals(&mut self) {
        // Pre-resolve every symbol's CallTarget once so runtime Call avoids HashMap lookups.
        for symbol in &mut self.symbols {
            if let Some(&code) = self.names.get(&symbol.name) {
                symbol.call_target = CallTarget::Code(code);
            }
        }
        // Group codes by body to assign dense local variable slots for self-contained code ranges.
        let mut by_body: Vec<Vec<usize>> = vec![Vec::new(); self.bodies.len()];
        for (code_id, code) in self.codes.iter().enumerate() {
            by_body[code.body].push(code_id);
        }
        for (body_id, code_ids) in by_body.into_iter().enumerate() {
            if code_ids.is_empty() {
                continue;
            }
            let body_len = self.bodies[body_id].instructions.len();
            if body_len == 0 {
                continue;
            }
            let mut entries: Vec<usize> = code_ids
                .iter()
                .map(|&cid| self.codes[cid].entry)
                .collect();
            entries.sort_unstable();
            entries.dedup();
            // Build partitions [start, end)
            for (pi, &start) in entries.iter().enumerate() {
                let end = entries.get(pi + 1).copied().unwrap_or(body_len);
                if start >= end {
                    continue;
                }
                let insns = &self.bodies[body_id].instructions;
                let mut self_contained = true;
                // Check jumps inside [start, end) stay in [start, end] or jump to body_len.
                for ins in &insns[start..end] {
                    if let Some(t) = ins.target {
                        if !((start..=end).contains(&t) || t == body_len) {
                            self_contained = false;
                            break;
                        }
                    }
                }
                if !self_contained {
                    continue;
                }
                // Check no instruction outside [start, end) jumps into [start, end).
                if entries.len() > 1 {
                    for (idx, ins) in insns.iter().enumerate() {
                        if idx >= start && idx < end {
                            continue;
                        }
                        if let Some(t) = ins.target {
                            if t >= start && t < end {
                                self_contained = false;
                                break;
                            }
                        }
                    }
                }
                if !self_contained {
                    continue;
                }
                // Assign dense local slots for all local (-7) accesses in [start, end).
                let mut slot_map: FxHashMap<Arc<str>, u16> = FxHashMap::default();
                let mut overflow = false;
                for ins in &insns[start..end] {
                    if !ins.variable() {
                        continue;
                    }
                    let Some(sym_id) = ins.symbol else {
                        continue;
                    };
                    let sym = &self.symbols[sym_id];
                    let scope = instruction_scope(*ins, sym);
                    if scope == -7 && sym.arg_kind == ArgKind::None {
                        if !slot_map.contains_key(&sym.name) {
                            let next = slot_map.len();
                            if next >= u16::MAX as usize {
                                overflow = true;
                                break;
                            }
                            slot_map.insert(sym.name.clone(), next as u16);
                        }
                    }
                }
                if overflow || slot_map.is_empty() {
                    continue;
                }
                let count = slot_map.len() as u16;
                for ins in &mut self.bodies[body_id].instructions[start..end] {
                    if !ins.variable() {
                        continue;
                    }
                    if let Some(sym_id) = ins.symbol {
                        let sym = &self.symbols[sym_id];
                        // Assign the local slot to direct local (-7) instructions AND any
                        // stack-scoped/indexed accesses (`variable_access() != 0xa0`, e.g. `arr[i]`
                        // whose `-7` scope is pushed on the stack while `ins.immediate == 0`).
                        // Direct non-local accesses (`variable_access() == 0xa0`, e.g. `self.x` or
                        // `global.x`) MUST keep `local_slot = u16::MAX` so the `Store` fast path
                        // never misroutes them into `locals_stack`.
                        let scope = instruction_scope(*ins, sym);
                        if sym.arg_kind == ArgKind::None
                            && (scope == -7 || ins.variable_access() != 0xa0)
                        {
                            if let Some(&slot) = slot_map.get(&sym.name) {
                                ins.local_slot = slot;
                            }
                        }
                    }
                }
                for &cid in &code_ids {
                    if self.codes[cid].entry == start {
                        self.codes[cid].fast_locals = count;
                    }
                }
            }
        }
    }

    fn read_scripts(&mut self, archive: &Archive<'_>) -> Result<()> {
        for pointer in archive.list(b"SCPT")? {
            let mut reader = archive.at(b"SCPT", pointer)?;
            let name = archive.string(reader.pointer()?)?;
            let raw = reader.int()?;
            let code = if raw == -1 {
                None
            } else {
                Some((raw as u32 & 0x7fff_ffff) as usize)
            };
            if let Some(code) = code {
                if code >= self.codes.len() {
                    return Err(Error::new(format!(
                        "invalid script entry {code} for {name}"
                    )));
                }
                if self.info.legacy_scripts() || self.codes[code].offset != 0 {
                    self.names.entry(name).or_insert(code);
                }
            }
            self.scripts.push(code);
        }
        if archive
            .range(b"GLOB")
            .is_some_and(|range| !range.is_empty())
        {
            let mut reader = archive.open(b"GLOB")?;
            let count = reader.count(4)?;
            for _ in 0..count {
                let code = reader.pointer()?;
                if code >= self.codes.len() {
                    return Err(Error::new(format!("invalid global initializer {code}")));
                }
                self.initializers.push(code);
            }
        }
        Ok(())
    }

    fn read_symbols(
        &mut self,
        archive: &Archive<'_>,
        addresses: &FxHashMap<usize, (usize, usize)>,
    ) -> Result<()> {
        let legacy = self.info.bytecode <= 14;
        for tag in [b"VARI", b"FUNC"] {
            let function = tag == b"FUNC";
            let Some(range) = archive.range(tag).filter(|range| !range.is_empty()) else {
                continue;
            };
            let mut reader = archive.open(tag)?;
            let count = if legacy {
                range.len() / 12
            } else if function {
                reader.count(12)?
            } else {
                reader.skip(12)?;
                reader.remaining() / 20
            };
            self.symbols.reserve(count);
            for _ in 0..count {
                let name = archive.string(reader.pointer()?)?;
                let scope = if legacy || function {
                    None
                } else {
                    let scope = reader.int()?;
                    reader.skip(4)?;
                    Some(scope)
                };
                let occurrences = reader.uint()? as usize;
                let first = reader.pointer()?;
                if occurrences > addresses.len() {
                    return Err(Error::new(format!("invalid occurrence count for {name}")));
                }
                if occurrences == 0 {
                    continue;
                }
                let id = self.symbols.len();
                let arg_kind = if function {
                    ArgKind::None
                } else {
                    ArgKind::from_name(&name)
                };
                let inst_field = if function {
                    None
                } else {
                    InstField::from_name(&name)
                };
                let builtin_var = if function {
                    None
                } else {
                    BuiltinVar::from_name(&name)
                };
                self.symbols.push(Symbol {
                    name: name.clone(),
                    scope,
                    arg_kind,
                    inst_field,
                    builtin_var,
                    call_target: CallTarget::Builtin,
                });
                let mut address = if function && !self.info.legacy_scripts() {
                    first
                        .checked_sub(4)
                        .ok_or_else(|| Error::new("invalid FUNC pointer"))?
                } else {
                    first
                };
                for _ in 0..occurrences {
                    let &(body, index) = addresses.get(&address).ok_or_else(|| {
                        Error::new(format!(
                            "reference to {name} outside an instruction at {address:#x}"
                        ))
                    })?;
                    let instruction = &mut self.bodies[body].instructions[index];
                    if !instruction.takes_symbol(function)
                        || instruction.symbol.replace(id).is_some()
                    {
                        return Err(Error::new(format!(
                            "invalid relocation for {name} at {address:#x}"
                        )));
                    }
                    address = address
                        .checked_add((instruction.operand & 0x07ff_ffff) as usize)
                        .ok_or_else(|| Error::new("reference chain overflow"))?;
                }
            }
        }
        for body in &self.bodies {
            for instruction in &body.instructions {
                if (instruction.variable() || instruction.opcode == Opcode::Call)
                    && instruction.symbol.is_none()
                {
                    return Err(Error::new(format!(
                        "unresolved reference at {:#x}",
                        instruction.address
                    )));
                }
            }
        }
        Ok(())
    }
}

#[inline(always)]
pub(crate) fn instruction_scope(instruction: Instruction, symbol: &Symbol) -> i32 {
    match instruction.opcode {
        Opcode::PushGlobal => -5,
        Opcode::PushLocal => -7,
        Opcode::PushBuiltin => -6,
        _ if instruction.variable_access() == 0xe0 => {
            crate::vm::INSTANCE_BASE + i32::from(instruction.immediate)
        }
        _ if instruction.immediate == 0 && symbol.scope.is_some_and(|scope| scope < 0) => {
            symbol.scope.unwrap()
        }
        _ => i32::from(instruction.immediate),
    }
}

fn offset_to_index(instructions: &[Instruction], address: usize, end: usize) -> Result<usize> {
    if address == end {
        return Ok(instructions.len());
    }
    instructions
        .binary_search_by_key(&address, |ins| ins.address)
        .map_err(|_| {
            Error::new(format!(
                "jump or entry at non-instruction address {address:#x}"
            ))
        })
}

fn read_info(archive: &Archive<'_>) -> Result<GameInfo> {
    let mut reader = archive.open(b"GEN8")?;
    reader.skip(1)?;
    let bytecode = reader.byte()?;
    if !(13..=17).contains(&bytecode) {
        return Err(Error::new(format!(
            "unsupported GameMaker bytecode version {bytecode}"
        )));
    }
    reader.skip(10)?;
    let last_instance = reader.uint()?;
    reader.skip(4)?; // last_tile
    let game_id = reader.uint()?;
    reader.skip(16)?;
    let name = archive.string(reader.pointer()?)?;
    let header_version = [
        reader.uint()?,
        reader.uint()?,
        reader.uint()?,
        reader.uint()?,
    ];
    let mut version = header_version;
    for (tag, minimum) in [
        (b"TGIN", [2, 2, 1, 0]),
        (b"SEQN", [2, 3, 0, 0]),
        (b"FEDS", [2, 3, 6, 0]),
        (b"FEAT", [2022, 8, 0, 0]),
        (b"PSEM", [2023, 2, 0, 0]),
        (b"UILR", [2024, 13, 0, 0]),
    ] {
        if archive.has(tag) {
            version = version.max(minimum);
        }
    }
    let width = reader.uint()?;
    let height = reader.uint()?;
    reader.skip(32)?;
    let display_name = archive.string(reader.pointer()?)?;
    reader.skip(if bytecode >= 14 { 24 } else { 20 })?;
    let count = reader.count(4)?;
    let room_order = (0..count)
        .map(|_| reader.int())
        .collect::<Result<Vec<_>>>()?;
    let fps = if version[0] >= 2 && reader.remaining() >= 44 {
        reader.skip(40)?;
        reader.single()?
    } else {
        0.0
    };
    Ok(GameInfo {
        name,
        display_name,
        bytecode,
        header_version,
        version,
        width,
        height,
        last_instance,
        room_order,
        fps,
        game_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::Type;

    #[test]
    fn local_slot_includes_indexed_local_arrays_and_excludes_non_local_direct_stores() {
        let make_ins = |opcode: Opcode, immediate: i16, access: u8| Instruction {
            address: 0,
            opcode,
            first: Type::Variable,
            second: Type::Variable,
            immediate,
            extra: 0,
            comparison: 0,
            operand: u64::from(access) << 24,
            target: None,
            symbol: Some(0),
            local_slot: u16::MAX,
        };
        let mut program = Program {
            info: GameInfo {
                name: Arc::from("test"),
                display_name: Arc::from("test"),
                bytecode: 17,
                header_version: [2, 0, 0, 0],
                version: [2023, 1, 0, 0],
                width: 640,
                height: 480,
                last_instance: 100_000,
                room_order: vec![],
                fps: 60.0,
                game_id: 1,
            },
            codes: vec![Code {
                name: Arc::from("test_fn"),
                locals: 1,
                arguments: 0,
                offset: 0,
                byte_len: 0,
                body: 0,
                entry: 0,
                fast_locals: 0,
            }],
            chunks: BTreeMap::new(),
            strings: vec![],
            bodies: vec![Body {
                instructions: vec![
                    // 0: var __layers = ... (direct local store, access=0xa0, imm=-7)
                    make_ins(Opcode::Store, -7, 0xa0),
                    // 1: __layers[0] (indexed array read, access=0x00, imm=0, scope -7 on stack)
                    make_ins(Opcode::Push, 0, 0x00),
                    // 2: self.__layers = ... (direct instance store, access=0xa0, imm=-1)
                    make_ins(Opcode::Store, -1, 0xa0),
                    // 3: global.__layers = ... (direct global store, access=0xa0, imm=-5)
                    make_ins(Opcode::Store, -5, 0xa0),
                ],
            }],
            symbols: vec![Symbol {
                name: Arc::from("__layers"),
                scope: Some(-7),
                arg_kind: ArgKind::None,
                inst_field: None,
                builtin_var: None,
                call_target: CallTarget::Builtin,
            }],
            initializers: vec![],
            scripts: vec![],
            names: FxHashMap::default(),
        };
        program.resolve_targets_and_locals();
        let insns = &program.bodies[0].instructions;
        assert_eq!(program.codes[0].fast_locals, 1);
        assert_eq!(insns[0].local_slot, 0);
        assert_eq!(insns[1].local_slot, 0);
        assert_eq!(insns[2].local_slot, u16::MAX);
        assert_eq!(insns[3].local_slot, u16::MAX);
    }
}
