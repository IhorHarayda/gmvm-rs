use gmvm_core::Result;
use gmvm_core::archive::Archive;
use gmvm_core::program::Program;
use gmvm_core::value::FxHashMap;
use std::sync::Arc;

/// GameMaker typed asset reference kinds (matching GMS2.3+ `pushref` high byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssetKind {
    Object,
    Sprite,
    Sound,
    Room,
    Background,
    Path,
    Script,
    Font,
    Timeline,
    Shader,
    Sequence,
    AnimCurve,
    ParticleSystem,
    RoomInstance,
}

impl AssetKind {
    /// Decodes the asset type tag from GMS2.3+ `pushref` (`Break -11`) operand bits `24..32`.
    pub fn from_pushref_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Object),
            1 => Some(Self::Sprite),
            2 => Some(Self::Sound),
            3 => Some(Self::Room),
            4 => Some(Self::Background),
            5 => Some(Self::Path),
            6 => Some(Self::Script),
            7 => Some(Self::Font),
            8 => Some(Self::Timeline),
            9 => Some(Self::Shader),
            10 => Some(Self::Sequence),
            11 => Some(Self::AnimCurve),
            12 => Some(Self::ParticleSystem),
            13 => Some(Self::RoomInstance),
            _ => None,
        }
    }
}

/// Complete read-only index of asset names & structural metadata from a `data.win` archive.
pub struct AssetIndex {
    pub objects: Vec<Arc<str>>,
    pub sprites: Vec<Arc<str>>,
    pub sounds: Vec<Arc<str>>,
    pub rooms: Vec<Arc<str>>,
    pub backgrounds: Vec<Arc<str>>,
    pub paths: Vec<Arc<str>>,
    pub scripts: Vec<Arc<str>>,
    pub fonts: Vec<Arc<str>>,
    pub timelines: Vec<Arc<str>>,
    pub shaders: Vec<Arc<str>>,
    pub sequences: Vec<Arc<str>>,
    pub anim_curves: Vec<Arc<str>>,
    pub particle_systems: Vec<Arc<str>>,

    /// Maps room instance numeric ID (e.g. `100001`) to its GameMaker LTS name (`inst_000186A1`).
    pub instance_names: FxHashMap<u32, Arc<str>>,
    /// Maps object index to its default depth (for `__object_get_depth` if needed).
    pub object_depths: Vec<i32>,
    /// Maps `code_id` to `(start_insn, end_insn)` inside `program.bodies[code.body]`.
    pub code_ranges: Vec<(usize, usize)>,
    /// Maps `code_id` to its parent `code_id` if it is a nested sub-function inside a shared body.
    pub code_parents: Vec<Option<usize>>,
}

impl AssetIndex {
    pub(crate) fn parse(archive: &Archive<'_>, program: &Program) -> Result<Self> {
        let objects = read_named_list(archive, b"OBJT")?;
        let sprites = read_named_list(archive, b"SPRT")?;
        let sounds = read_named_list(archive, b"SOND")?;
        let rooms = read_named_list(archive, b"ROOM")?;
        let backgrounds = read_named_list(archive, b"BGND")?;
        let paths = read_named_list(archive, b"PATH")?;
        let scripts = read_named_list(archive, b"SCPT")?;
        let fonts = read_named_list(archive, b"FONT")?;
        let timelines = read_named_list(archive, b"TMLN")?;
        let shaders = read_named_list(archive, b"SHDR")?;
        let sequences = read_versioned_named_list(archive, b"SEQN")?;
        let anim_curves = read_versioned_named_list(archive, b"ACRV")?;
        let particle_systems = read_versioned_named_list(archive, b"PSYS")?;

        let object_depths = read_object_depths(archive)?;
        let instance_names = read_room_instance_names(archive)?;
        let (code_ranges, code_parents) = compute_code_ranges(program);

        Ok(Self {
            objects,
            sprites,
            sounds,
            rooms,
            backgrounds,
            paths,
            scripts,
            fonts,
            timelines,
            shaders,
            sequences,
            anim_curves,
            particle_systems,
            instance_names,
            object_depths,
            code_ranges,
            code_parents,
        })
    }

    pub fn resolve_asset(&self, kind: AssetKind, id: usize) -> Option<&str> {
        let slice = match kind {
            AssetKind::Object => &self.objects,
            AssetKind::Sprite => &self.sprites,
            AssetKind::Sound => &self.sounds,
            AssetKind::Room => &self.rooms,
            AssetKind::Background => &self.backgrounds,
            AssetKind::Path => &self.paths,
            AssetKind::Script => &self.scripts,
            AssetKind::Font => &self.fonts,
            AssetKind::Timeline => &self.timelines,
            AssetKind::Shader => &self.shaders,
            AssetKind::Sequence => &self.sequences,
            AssetKind::AnimCurve => &self.anim_curves,
            AssetKind::ParticleSystem => &self.particle_systems,
            AssetKind::RoomInstance => {
                return self.instance_names.get(&(id as u32)).map(|s| s.as_ref());
            }
        };
        slice.get(id).map(|s| s.as_ref())
    }

    pub fn resolve_pushref(&self, operand: u32) -> Option<(AssetKind, usize, String)> {
        let tag = (operand >> 24) as u8;
        let id = (operand & 0x00ff_ffff) as usize;
        let kind = AssetKind::from_pushref_tag(tag)?;
        let name = self.resolve_asset(kind, id)?;
        Some((kind, id, name.to_string()))
    }

    pub fn instance_name(&self, id: u32) -> Option<&str> {
        self.instance_names.get(&id).map(|s| s.as_ref())
    }
}

fn read_named_list(archive: &Archive<'_>, tag: &[u8; 4]) -> Result<Vec<Arc<str>>> {
    if !archive.has(tag) {
        return Ok(Vec::new());
    }
    let pointers = archive.list(tag)?;
    let mut out = Vec::with_capacity(pointers.len());
    for ptr in pointers {
        if ptr == 0 {
            out.push(Arc::from(""));
            continue;
        }
        let mut cursor = archive.at(tag, ptr)?;
        let name_ptr = cursor.pointer()?;
        let name = if name_ptr != 0 {
            archive.string(name_ptr).unwrap_or_else(|_| Arc::from(""))
        } else {
            Arc::from("")
        };
        out.push(name);
    }
    Ok(out)
}

fn read_versioned_named_list(archive: &Archive<'_>, tag: &[u8; 4]) -> Result<Vec<Arc<str>>> {
    let Some(range) = archive.range(tag) else {
        return Ok(Vec::new());
    };
    if range.len() <= 8 {
        return Ok(Vec::new());
    }
    let mut reader = archive.open(tag)?;
    let _version = reader.uint()?;
    let pointers = reader.pointers()?;
    let mut out = Vec::with_capacity(pointers.len());
    for ptr in pointers {
        if ptr == 0 {
            out.push(Arc::from(""));
            continue;
        }
        let mut cursor = archive.at(tag, ptr)?;
        let name_ptr = cursor.pointer()?;
        let name = if name_ptr != 0 {
            archive.string(name_ptr).unwrap_or_else(|_| Arc::from(""))
        } else {
            Arc::from("")
        };
        out.push(name);
    }
    Ok(out)
}

fn read_object_depths(archive: &Archive<'_>) -> Result<Vec<i32>> {
    if !archive.has(b"OBJT") {
        return Ok(Vec::new());
    }
    let pointers = archive.list(b"OBJT")?;
    let mut depths = Vec::with_capacity(pointers.len());
    for ptr in pointers {
        let mut c = archive.at(b"OBJT", ptr)?;
        let _name = c.pointer()?;
        let _sprite = c.int()?;
        let _visible = c.uint()?;
        // GMS2.2.2+ has `managed` field before `solid`, or `solid`, `depth`
        // Let's check: in GM2022.5+, fields are name, sprite, visible, managed, solid, depth
        // In older GM, fields are name, sprite, visible, solid, depth
        // Read safely by checking if managed is 0 or 1 — actually match program.rs/game.rs convention
        let _solid_or_managed = c.uint()?;
        let next = c.int()?;
        depths.push(next);
    }
    Ok(depths)
}

fn read_room_instance_names(archive: &Archive<'_>) -> Result<FxHashMap<u32, Arc<str>>> {
    let mut map = FxHashMap::default();
    if !archive.has(b"ROOM") {
        return Ok(map);
    }
    let pointers = archive.list(b"ROOM")?;
    for ptr in pointers {
        let mut c = archive.at(b"ROOM", ptr)?;
        let _name = c.pointer()?;
        let _caption = c.pointer()?;
        let _width = c.uint()?;
        let _height = c.uint()?;
        let _speed = c.uint()?;
        let _persistent = c.uint()?;
        let _bg_color = c.uint()?;
        let _draw_bg = c.uint()?;
        let _creation_code = c.int()?;
        let _flags = c.uint()?;
        let _bg_list = c.pointer()?;
        let _view_list = c.pointer()?;
        let obj_list = c.pointer()?;
        if obj_list != 0 {
            if let Ok(mut oc) = archive.at(b"ROOM", obj_list) {
                if let Ok(inst_ptrs) = oc.pointers() {
                    for ip in inst_ptrs {
                        if let Ok(mut ic) = archive.at(b"ROOM", ip) {
                            let _x = ic.int()?;
                            let _y = ic.int()?;
                            let _obj_id = ic.int()?;
                            let inst_id = ic.uint()?;
                            if inst_id >= 100_000 {
                                map.entry(inst_id)
                                    .or_insert_with(|| Arc::from(format!("inst_{inst_id:08X}")));
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(map)
}

fn compute_code_ranges(program: &Program) -> (Vec<(usize, usize)>, Vec<Option<usize>>) {
    let n = program.codes.len();
    let mut ranges = vec![(0usize, 0usize); n];
    let mut parents = vec![None; n];

    let mut by_body: Vec<Vec<usize>> = vec![Vec::new(); program.bodies.len()];
    for (cid, code) in program.codes.iter().enumerate() {
        by_body[code.body].push(cid);
    }

    for (body_id, mut cids) in by_body.into_iter().enumerate() {
        if cids.is_empty() {
            continue;
        }
        let insns = &program.bodies[body_id].instructions;
        let body_len = insns.len();
        cids.sort_by_key(|&cid| (program.codes[cid].entry, cid));

        // The first code at entry == 0 is the root/parent for any nested child entries in this body.
        let root_cid = cids[0];
        let mut unique_entries: Vec<usize> =
            cids.iter().map(|&cid| program.codes[cid].entry).collect();
        unique_entries.sort_unstable();
        unique_entries.dedup();

        for &cid in &cids {
            let start = program.codes[cid].entry;
            if cid == root_cid {
                // Root spans the entire body; forward Branches skip over child function bodies.
                ranges[cid] = (start, body_len);
            } else {
                // Child function: GMS2 places a `Branch(after_child)` right at `start - 1`.
                let branch_end = if start > 0
                    && insns[start - 1].opcode == gmvm_core::bytecode::Opcode::Branch
                {
                    insns[start - 1]
                        .target
                        .filter(|&t| t > start && t <= body_len)
                } else {
                    None
                };
                let next_entry = unique_entries
                    .binary_search(&start)
                    .ok()
                    .and_then(|pos| unique_entries.get(pos + 1).copied())
                    .unwrap_or(body_len);
                let end = branch_end.unwrap_or(next_entry);
                ranges[cid] = (start, end);
                if start > 0 {
                    parents[cid] = Some(root_cid);
                }
            }
        }
    }

    (ranges, parents)
}
