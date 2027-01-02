use std::collections::BTreeMap;

// Emits a small independent archive with the same binary layout as a VM export.
pub fn demo(version: u8) -> Vec<u8> {
    let mut w = Writer::new(version);
    let mut bodies: Vec<(&str, Vec<Op>)> = vec![
        (
            "gml_Object_obj_marker_Create_0",
            vec![Op::Push(0), Op::Store(-5, "ticks"), Op::Exit],
        ),
        (
            "gml_Object_obj_marker_Step_0",
            vec![
                Op::Load(-5, "ticks"),
                Op::Push(1),
                Op::Raw(0x0c, 0x52, 0),
                Op::StoreVar(-5, "ticks"),
                Op::Push(39),
                Op::Box,
                Op::Call("keyboard_check", 1),
                Op::Raw(0x07, 0x45, 0),
                Op::Branch(0xb8, 13),
                Op::Load(-1, "x"),
                Op::Push(2),
                Op::Raw(0x0c, 0x52, 0),
                Op::StoreVar(-1, "x"),
                Op::Exit,
            ],
        ),
        (
            "gml_Object_obj_marker_Draw_0",
            vec![
                Op::PushLong(0x00f0a54b),
                Op::Raw(0x07, 0x53, 0),
                Op::Call("draw_set_color", 1),
                Op::Pop,
                Op::Push(0),
                Op::Box,
                Op::Push(48),
                Op::Box,
                Op::Load(-1, "x"),
                Op::Push(12),
                Op::Raw(0x0c, 0x52, 0),
                Op::Push(36),
                Op::Box,
                Op::Load(-1, "x"),
                Op::Call("draw_rectangle", 5),
                Op::Pop,
                Op::Exit,
            ],
        ),
        (
            "gml_Script_mix",
            vec![
                Op::Load(-6, "argument0"),
                Op::Load(-6, "argument1"),
                Op::Raw(0x0d, 0x55, 0),
                Op::Return,
            ],
        ),
        (
            "gml_Script_call_mix",
            vec![
                Op::Push(4),
                Op::Box,
                Op::Push(11),
                Op::Box,
                Op::Call("gml_Script_mix", 2),
                Op::Return,
            ],
        ),
        (
            "gml_Script_sum",
            vec![
                Op::Push(0),
                Op::Store(-7, "i"),
                Op::Push(0),
                Op::Store(-7, "total"),
                Op::Load(-7, "total"),
                Op::Load(-7, "i"),
                Op::Raw(0x0c, 0x55, 0),
                Op::StoreVar(-7, "total"),
                Op::Load(-7, "i"),
                Op::Push(1),
                Op::Raw(0x0c, 0x52, 0),
                Op::StoreVar(-7, "i"),
                Op::Load(-7, "i"),
                Op::Push(4),
                Op::Raw(0x15, 0x52, 0x0100),
                Op::Branch(0xb7, 4),
                Op::Load(-7, "total"),
                Op::Return,
            ],
        ),
        ("gml_Script_endless", vec![Op::Branch(0xb6, 0)]),
        (
            "gml_Script_array",
            vec![
                Op::Push(2),
                Op::Box,
                Op::Call("array_create", 1),
                Op::StoreVar(-7, "values"),
                Op::Push(77),
                Op::Box,
                Op::Push(1),
                Op::Box,
                Op::Load(-7, "values"),
                Op::Call("array_set", 3),
                Op::Pop,
                Op::Push(1),
                Op::Box,
                Op::Load(-7, "values"),
                Op::Call("array_get", 2),
                Op::Return,
            ],
        ),
        (
            "gml_Script_with_demo",
            vec![
                Op::Push(0),
                Op::Branch(0xba, 6),
                Op::Load(-5, "ticks"),
                Op::Push(10),
                Op::Raw(0x0c, 0x52, 0),
                Op::StoreVar(-5, "ticks"),
                Op::Branch(0xbb, 2),
                Op::Load(-5, "ticks"),
                Op::Return,
            ],
        ),
        (
            "gml_Script_change_demo",
            vec![
                Op::String("-game \"child build.win\" \"one argument\""),
                Op::Raw(0x07, 0x56, 0),
                Op::String("/child"),
                Op::Raw(0x07, 0x56, 0),
                Op::Call("game_change", 2),
                Op::Pop,
                Op::Exit,
            ],
        ),
        (
            "gml_Script_destroy_demo",
            vec![
                Op::Push(0),
                Op::Branch(0xba, 7),
                Op::Call("instance_destroy", 0),
                Op::Pop,
                Op::Load(-1, "x"),
                Op::StoreVar(-5, "after_destroy"),
                Op::Branch(0xb6, 7),
                Op::Branch(0xbb, 2),
                Op::Load(-5, "after_destroy"),
                Op::Return,
            ],
        ),
        (
            "gml_Script_ret_big",
            vec![
                Op::PushLong(9_007_199_254_740_993),
                Op::Raw(0x07, 0x53, 0),
                Op::Return,
            ],
        ),
        (
            "gml_Script_signed_mod",
            vec![
                Op::Push(-10),
                Op::Push(3),
                Op::Raw(0x0b, 0x22, 0),
                Op::Box,
                Op::Return,
            ],
        ),
        (
            "gml_Script_real_div",
            vec![
                Op::PushReal(11.9),
                Op::PushReal(2.9),
                Op::Raw(0x0a, 0, 0),
                Op::Raw(0x07, 0x50, 0),
                Op::Return,
            ],
        ),
    ];
    if version == 17 {
        bodies.push((
            "gml_GlobalScript_modern",
            vec![
                Op::Branch(0xb6, 4),
                Op::Push(257),
                Op::Box,
                Op::Return,
                Op::Exit,
            ],
        ));
        // The parent skips the child through a branch. The child gets its own entry.
        bodies.push(("gml_Script_modern_child", Vec::new()));
        bodies.push((
            "gml_Script_call_modern",
            vec![
                Op::Function("gml_Script_modern_child"),
                Op::Box,
                Op::Push(-1),
                Op::Box,
                Op::Call("method", 2),
                Op::StoreVar(-7, "method_value"),
                Op::Push(-1),
                Op::Box,
                Op::Load(-7, "method_value"),
                Op::Raw(0x99, 0x05, 0),
                Op::Return,
            ],
        ));
    }

    w.chunk(b"GEN8", |w| {
        w.bytes.extend_from_slice(&[1, version, 0, 0]);
        w.zeros(36);
        w.string_pointer("gmvm_demo");
        let major = if version >= 16 { 2 } else { 1 };
        w.ints(&[major, if major == 1 { 4 } else { 0 }, 0, 0, 192, 96]);
        w.zeros(32);
        w.string_pointer("GMVM Bytecode Demo");
        w.zeros(if version >= 14 { 24 } else { 20 });
        w.ints(&[1, 0]);
        if major == 2 {
            w.zeros(40);
            w.uint(60_f32.to_bits());
            w.zeros(20);
        }
    });
    if version == 17 {
        w.chunk(b"SEQN", |_| {});
    }
    w.chunk(b"CODE", |w| w.code(&bodies));
    w.chunk(b"VARI", |w| w.symbols(false));
    w.chunk(b"FUNC", |w| w.symbols(true));
    w.chunk(b"SCPT", |w| {
        w.uint(1);
        let pointer = w.reserve();
        w.fix(pointer, w.bytes.len());
        w.string_pointer("mix");
        w.uint(3);
    });
    w.chunk(b"OBJT", |w| {
        w.uint(1);
        let pointer = w.reserve();
        w.fix(pointer, w.bytes.len());
        w.string_pointer("obj_marker");
        w.ints(&[u32::MAX, 1, 0, 0, 0, (-100_i32) as u32, u32::MAX]);
        w.zeros(48);
        w.uint(15);
        let kinds: Vec<_> = (0..15).map(|_| w.reserve()).collect();
        for (kind, pointer) in kinds.into_iter().enumerate() {
            w.fix(pointer, w.bytes.len());
            let code = match kind {
                0 => Some(0),
                3 => Some(1),
                8 => Some(2),
                _ => None,
            };
            if let Some(code) = code {
                w.uint(1);
                let event = w.reserve();
                w.fix(event, w.bytes.len());
                w.ints(&[0, 1]);
                let action = w.reserve();
                w.fix(action, w.bytes.len());
                w.zeros(32);
                w.uint(code);
                w.zeros(20);
            } else {
                w.uint(0);
            }
        }
    });
    w.chunk(b"ROOM", |w| {
        w.uint(1);
        let pointer = w.reserve();
        w.fix(pointer, w.bytes.len());
        w.string_pointer("rm_demo");
        w.ints(&[0, 192, 96, 60, 0, 0x241b15, 1, u32::MAX, 0, 0, 0]);
        let instances = w.reserve();
        w.uint(0);
        w.zeros(32);
        if version >= 16 {
            w.uint(0);
        }
        if version == 17 {
            w.uint(0);
        }
        w.fix(instances, w.bytes.len());
        w.uint(1);
        let placement = w.reserve();
        w.fix(placement, w.bytes.len());
        w.ints(&[
            24,
            36,
            0,
            100_001,
            u32::MAX,
            1_f32.to_bits(),
            1_f32.to_bits(),
        ]);
        if version == 17 {
            w.ints(&[1_f32.to_bits(), 0]);
        }
        w.ints(&[0xffff_ffff, 0]);
        if version >= 16 {
            w.uint(u32::MAX);
        }
    });
    w.finish()
}

enum Op {
    Raw(u8, u8, u16),
    Push(i16),
    PushLong(i64),
    PushReal(f64),
    String(&'static str),
    Box,
    Load(i16, &'static str),
    Store(i16, &'static str),
    StoreVar(i16, &'static str),
    Call(&'static str, u16),
    Function(&'static str),
    Branch(u8, usize),
    Return,
    Pop,
    Exit,
}

struct Writer {
    bytes: Vec<u8>,
    version: u8,
    strings: BTreeMap<&'static str, Vec<usize>>,
    string_indices: BTreeMap<&'static str, Vec<usize>>,
    variables: BTreeMap<(&'static str, i16), Vec<usize>>,
    functions: BTreeMap<&'static str, Vec<usize>>,
}

impl Writer {
    fn new(version: u8) -> Self {
        Self {
            bytes: b"FORM\0\0\0\0".to_vec(),
            version,
            strings: BTreeMap::new(),
            string_indices: BTreeMap::new(),
            variables: BTreeMap::new(),
            functions: BTreeMap::new(),
        }
    }

    fn uint(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn ints(&mut self, values: &[u32]) {
        for &value in values {
            self.uint(value);
        }
    }
    fn zeros(&mut self, size: usize) {
        self.bytes.resize(self.bytes.len() + size, 0);
    }

    fn reserve(&mut self) -> usize {
        let offset = self.bytes.len();
        self.uint(0);
        offset
    }

    fn fix(&mut self, offset: usize, value: usize) {
        self.set(offset, value as u32);
    }

    fn set(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn chunk(&mut self, tag: &[u8; 4], write: impl FnOnce(&mut Self)) {
        self.bytes.extend_from_slice(tag);
        let size = self.reserve();
        write(self);
        self.fix(size, self.bytes.len() - size - 4);
    }

    fn string_pointer(&mut self, name: &'static str) {
        let pointer = self.reserve();
        self.strings.entry(name).or_default().push(pointer);
    }

    fn word(&mut self, opcode: u8, types: u8, short: u16) {
        let (opcode, short) = if self.version <= 14 {
            let opcode = match opcode {
                0x07..=0x14 => opcode - 4,
                0x15 => 0x10 + (short >> 8) as u8,
                0x45 => 0x41,
                0x84 => 0xc0,
                0x9c..=0x9e | 0xb6..=0xb8 | 0xba..=0xbb | 0xd9 => opcode + 1,
                _ => opcode,
            };
            (
                opcode,
                if (0x11..=0x16).contains(&opcode) {
                    0
                } else {
                    short
                },
            )
        } else {
            (opcode, short)
        };
        self.uint((u32::from(opcode) << 24) | (u32::from(types) << 16) | u32::from(short));
    }

    fn instructions(&mut self, instructions: &[Op]) -> (usize, usize) {
        let start = self.bytes.len();
        let mut addresses = Vec::new();
        let mut jumps = Vec::new();
        for instruction in instructions {
            let address = self.bytes.len();
            addresses.push(address);
            match instruction {
                Op::Raw(op, ty, value) => self.word(*op, *ty, *value),
                Op::Push(v) => self.word(0x84, 15, *v as u16),
                Op::PushLong(value) => {
                    self.word(0xc0, 3, 0);
                    self.bytes.extend_from_slice(&value.to_le_bytes());
                }
                Op::PushReal(value) => {
                    self.word(0xc0, 0, 0);
                    self.bytes.extend_from_slice(&value.to_le_bytes());
                }
                Op::String(text) => {
                    self.word(0xc0, 6, 0);
                    let index = self.reserve();
                    self.strings.entry(text).or_default();
                    self.string_indices.entry(text).or_default().push(index);
                }
                Op::Box => self.word(0x07, 0x52, 0),
                Op::Load(scope, name) | Op::Store(scope, name) | Op::StoreVar(scope, name) => {
                    let (op, ty) = match instruction {
                        Op::Load(..) => (0xc0, 5),
                        Op::Store(..) => (0x45, 0x25),
                        _ => (0x45, 0x55),
                    };
                    self.word(op, ty, *scope as u16);
                    self.uint(0xa000_0000);
                    self.variables
                        .entry((name, *scope))
                        .or_default()
                        .push(address);
                }
                Op::Call(name, argc) => {
                    self.word(0xd9, 2, *argc);
                    self.uint(0);
                    self.functions.entry(name).or_default().push(address);
                }
                Op::Function(name) => {
                    self.word(0xc0, 2, 0);
                    self.uint(0);
                    self.functions.entry(name).or_default().push(address);
                }
                Op::Branch(op, target) => {
                    self.word(*op, 0, 0);
                    jumps.push((address, *target));
                }
                Op::Return => self.word(0x9c, 5, 0),
                Op::Pop => self.word(0x9e, 5, 0),
                Op::Exit => self.word(0x9d, 5, 0),
            }
        }
        addresses.push(self.bytes.len());
        for (address, target) in jumps {
            let displacement = (addresses[target] as i64 - address as i64) / 4;
            let op = self.bytes[address + 3];
            let mask = if self.version <= 14 {
                0xff_ffff
            } else {
                0x7f_ffff
            };
            self.set(
                address,
                (u32::from(op) << 24) | (displacement as u32 & mask),
            );
        }
        (start, self.bytes.len() - start)
    }

    fn code(&mut self, bodies: &[(&'static str, Vec<Op>)]) {
        self.uint(bodies.len() as u32);
        let pointers: Vec<_> = bodies.iter().map(|_| self.reserve()).collect();
        let mut parent = None;
        let streams: Vec<_> = if self.version >= 15 {
            bodies
                .iter()
                .map(|(name, ops)| {
                    if *name == "gml_Script_modern_child" {
                        return parent.unwrap();
                    }
                    let stream = self.instructions(ops);
                    if *name == "gml_GlobalScript_modern" {
                        parent = Some(stream);
                    }
                    stream
                })
                .collect()
        } else {
            Vec::new()
        };
        for (i, ((name, ops), pointer)) in bodies.iter().zip(pointers).enumerate() {
            self.fix(pointer, self.bytes.len());
            self.string_pointer(name);
            if self.version >= 15 {
                let (address, length) = streams[i];
                self.uint(length as u32);
                self.uint(1);
                let relative = address as i64 - self.bytes.len() as i64;
                self.uint(relative as i32 as u32);
                self.uint(if *name == "gml_Script_modern_child" {
                    4
                } else {
                    0
                });
            } else {
                let length_offset = self.reserve();
                let (_, length) = self.instructions(ops);
                self.fix(length_offset, length);
            }
        }
    }

    fn symbols(&mut self, function: bool) {
        if function {
            let symbols = std::mem::take(&mut self.functions);
            if self.version >= 15 {
                self.uint(symbols.len() as u32);
            }
            for (name, chain) in symbols {
                self.string_pointer(name);
                self.relocate(&chain, if self.version == 17 { 4 } else { 0 }, 0);
            }
            if self.version >= 15 {
                self.uint(0);
            }
        } else {
            let symbols = std::mem::take(&mut self.variables);
            if self.version >= 15 {
                self.zeros(12);
            }
            for ((name, scope), chain) in symbols {
                self.string_pointer(name);
                if self.version >= 15 {
                    self.ints(&[scope as i32 as u32, 0]);
                }
                self.relocate(&chain, 0, 0xa000_0000);
            }
        }
    }

    fn relocate(&mut self, chain: &[usize], bias: usize, mode: u32) {
        self.uint(chain.len() as u32);
        self.uint((chain[0] + bias) as u32);
        for pair in chain.windows(2) {
            self.set(pair[0] + 4, mode | (pair[1] - pair[0]) as u32);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.chunk(b"STRG", |w| {
            let strings = std::mem::take(&mut w.strings);
            w.uint(strings.len() as u32);
            let entries: Vec<_> = strings.keys().map(|_| w.reserve()).collect();
            for (id, ((name, references), entry)) in strings.into_iter().zip(entries).enumerate() {
                w.fix(entry, w.bytes.len());
                if let Some(indices) = w.string_indices.remove(name) {
                    for reference in indices {
                        w.fix(reference, id);
                    }
                }
                w.uint(name.len() as u32);
                for pointer in references {
                    w.fix(pointer, w.bytes.len());
                }
                w.bytes.extend_from_slice(name.as_bytes());
                w.bytes.push(0);
            }
        });
        self.fix(4, self.bytes.len() - 8);
        self.bytes
    }
}
