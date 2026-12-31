use crate::crypto::{b64_decode, b64_encode, crc32_ieee, md5_hex, sha1_hex, wildcard_match};
pub(crate) use crate::ds::DataStructures;
use crate::ds::{
    DataStructure, DsList, DsMap, DsNested, MpGrid, deserialize_ds_grid, deserialize_ds_list,
    deserialize_ds_map, serialize_ds_grid, serialize_ds_list, serialize_ds_map, value_to_json,
};
use crate::game::{CollisionShape, overlaps};
use crate::graphics::{Color, Gradient};
use crate::program::InstField;
use crate::render_state::{
    Camera, Fog, IDENTITY_MATRIX, ParticleColorMode, ParticleEmitter, ParticleSystem, ParticleType,
    PrimitiveBuilder, PrimitiveVertex, TextureRef, default_sprite_draw,
};
use crate::room_layers::{Backdrop, Layer, LayerData, LayerSprite, TileMap};
use crate::value::{Callable, FxHashMap, StructData, Variables};
use crate::vm::{ARRAY_LIMIT, Context, Receiver, TimeSource, array_get, array_index, array_set};
use crate::{Error, Result, Value, Vm};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) struct Random {
    state: [u32; 16],
    index: usize,
    seed: u32,
}

impl Default for Random {
    fn default() -> Self {
        let mut rng = Self {
            state: [0; 16],
            index: 0,
            seed: 0,
        };
        rng.reseed(0);
        rng
    }
}

impl Random {
    fn reseed(&mut self, seed: u32) {
        self.seed = seed;
        self.index = 0;
        let mut state = seed;
        for word in &mut self.state {
            state = state.wrapping_mul(214013).wrapping_add(2531011) >> 16;
            *word = state;
        }
    }

    pub(crate) fn next(&mut self) -> u32 {
        let r0 = self.state[self.index];
        let r13 = self.state[(self.index + 13) & 15];
        let r9 = self.state[(self.index + 9) & 15];
        let z1 = r0 ^ (r0 << 16) ^ r13 ^ (r13 << 15);
        let z2 = r9 ^ (r9 >> 11);
        let new = z1 ^ z2;
        self.state[self.index] = new;
        self.index = (self.index + 15) & 15;
        let previous = self.state[self.index];
        let tempered = new ^ ((new << 5) & 0xda44_2d24);
        let result = previous ^ (previous << 2) ^ z1 ^ (z1 << 18) ^ (z2 << 28) ^ tempered;
        self.state[self.index] = result;
        result
    }

    pub(crate) fn unit(&mut self) -> f64 {
        f64::from((self.next() & 0x7fff_ffff) as f32 / i32::MAX as f32)
    }
}

impl Vm {
    pub(crate) fn call_builtin(
        &mut self,
        name: &str,
        context: &Context,
        args: Vec<Value>,
        depth: usize,
    ) -> Result<Value> {
        use Value::{Array, Bool, Int, Long, Real, Text, Undefined};
        let get = |index: usize| args.get(index).cloned().unwrap_or_default();
        let num = |index: usize| args.get(index).map(Value::real).unwrap_or_default();
        let integer = |index: usize| args.get(index).map(Value::id).unwrap_or_default();
        let selector_arg = |index: usize| args.get(index).and_then(Value::selector_id).unwrap_or(-4);
        let yes = |index: usize| args.get(index).is_some_and(Value::truth);
        let text = |index: usize| get(index).to_string();
        let id = match context.this {
            Receiver::Instance(id) => Some(id),
            _ => None,
        };
        let ret = match name {
            "show_debug_message" | "show_debug_message_ext" => {
                let message = if name.ends_with("_ext") {
                    format_string(&text(0), &get(1))?
                } else {
                    text(0)
                };
                if self.debug_log.len() < 65_536 {
                    self.debug_log.push(message);
                }
                Undefined
            }
            "@@NullObject@@" | "@@Null@@" => Undefined,
            "@@This@@" => context.this.value(),
            "@@Other@@" => context.other.value(),
            "@@Global@@" => Int(-5),
            "@@GetInstance@@" => self.resolve_receiver(&get(0), context)?.value(),
            "@@CopyStatic@@" => Undefined,
            "@@throw@@" => {
                let err_val = get(0);
                let msg = format!("thrown: {err_val}");
                self.thrown = Some(err_val);
                return Err(Error::new(msg));
            }
            "method" | "@@Method@@" => self.bind_method(&get(1), get(0), context)?,
            "method_get_self" => match get(0) {
                Value::Method(method) => method.receiver.clone(),
                _ => Undefined,
            },
            "method_get_index" => match get(0) {
                Value::Method(method) => match &method.target {
                    Callable::Code(code) => Value::Function(*code),
                    Callable::Builtin(name) => Value::Builtin(name.clone()),
                },
                _ => Undefined,
            },
            "@@NewGMLArray@@" | "__yy_array_create" => Value::array(args),
            "@@NewGMLObject@@" => {
                let (proto, ctor_name) = match args.first() {
                    Some(Value::Function(code)) => {
                        let st = self.get_or_create_static(*code);
                        let cname = st.borrow().constructor.clone();
                        (Some(st), cname)
                    }
                    Some(Value::Method(m)) => match m.target {
                        Callable::Code(code) => {
                            let st = self.get_or_create_static(code);
                            let cname = st.borrow().constructor.clone();
                            (Some(st), cname)
                        }
                        Callable::Builtin(_) => (None, None),
                    },
                    Some(Value::Builtin(_)) => (None, None),
                    Some(other) => {
                        if let Ok(code) = self.script_code(other.id()) {
                            let st = self.get_or_create_static(code);
                            let cname = st.borrow().constructor.clone();
                            (Some(st), cname)
                        } else {
                            (None, None)
                        }
                    }
                    None => (None, None),
                };
                let result = Value::Struct(Rc::new(RefCell::new(StructData {
                    fields: FxHashMap::default(),
                    proto,
                    constructor: ctor_name,
                })));
                if !args.is_empty() {
                    let (function, rest) = args.split_first().unwrap();
                    self.call_value(
                        function.clone(),
                        result.clone(),
                        context,
                        rest.to_vec(),
                        depth,
                    )?;
                }
                result
            }
            "script_execute" => {
                let callable = get(0);
                let args = args.into_iter().skip(1).collect();
                self.call_value(callable, context.this.value(), context, args, depth)?
            }
            "script_execute_ext" => {
                let Array(items) = get(1) else {
                    return Err(Error::new("script_execute_ext requires an array"));
                };
                let args = items.borrow().clone();
                self.call_value(get(0), context.this.value(), context, args, depth)?
            }
            "script_exists" => Bool(
                matches!(
                    get(0),
                    Value::Function(_) | Value::Builtin(_) | Value::Method(_)
                ) || self.script_code(integer(0)).is_ok(),
            ),
            "is_undefined" | "is_nullish" => Bool(matches!(get(0), Undefined)),
            "is_bool" => Bool(matches!(get(0), Bool(_))),
            "is_int32" => Bool(matches!(get(0), Int(_))),
            "is_int64" => Bool(matches!(get(0), Long(_))),
            "is_real" | "is_numeric" => Bool(get(0).is_number()),
            "is_string" => Bool(matches!(get(0), Text(_))),
            "is_array" => Bool(matches!(get(0), Array(_))),
            "is_struct" => Bool(matches!(get(0), Value::Struct(_))),
            "is_method" => Bool(matches!(
                get(0),
                Value::Method(_) | Value::Function(_) | Value::Builtin(_)
            )),
            "is_nan" => Bool(num(0).is_nan()),
            "is_infinity" => Bool(num(0).is_infinite()),
            "is_handle" => Bool(matches!(get(0), Value::Asset(_))),
            "typeof" => Text(Arc::from(match get(0) {
                Undefined => "undefined",
                Bool(_) => "bool",
                Int(_) => "int32",
                Long(_) => "int64",
                Real(_) => "number",
                Text(_) => "string",
                Array(_) => "array",
                Value::Struct(_) => "struct",
                Value::Function(_) | Value::Builtin(_) | Value::Method(_) => "method",
                Value::Asset(_) => "ref",
            })),
            "real" => {
                let value = get(0);
                if let Text(text) = value {
                    Real(
                        text.trim()
                            .parse()
                            .map_err(|_| Error::new(format!("invalid real {text:?}")))?,
                    )
                } else {
                    Real(value.real())
                }
            }
            "int64" => Long(get(0).integer()),
            "bool" => Bool(get(0).truth()),
            "abs" => Real(num(0).abs()),
            "sign" => Real(if num(0) == 0.0 { 0.0 } else { num(0).signum() }),
            "floor" => Real(num(0).floor()),
            "ceil" => Real(num(0).ceil()),
            "round" => Real(num(0).round_ties_even()),
            "frac" => Real(num(0).fract()),
            "sqr" => Real(num(0).powi(2)),
            "sqrt" => Real(num(0).sqrt()),
            "power" => Real(num(0).powf(num(1))),
            "exp" => Real(num(0).exp()),
            "ln" => Real(num(0).ln()),
            "log2" => Real(num(0).log2()),
            "log10" => Real(num(0).log10()),
            "logn" => Real(num(1).log(num(0))),
            "sin" => Real(num(0).sin()),
            "cos" => Real(num(0).cos()),
            "tan" => Real(num(0).tan()),
            "arcsin" => Real(num(0).asin()),
            "arccos" => Real(num(0).acos()),
            "arctan" => Real(num(0).atan()),
            "arctan2" => Real(num(0).atan2(num(1))),
            "dsin" => Real(num(0).to_radians().sin()),
            "dcos" => Real(num(0).to_radians().cos()),
            "dtan" => Real(num(0).to_radians().tan()),
            "darcsin" => Real(num(0).asin().to_degrees()),
            "darccos" => Real(num(0).acos().to_degrees()),
            "darctan" => Real(num(0).atan().to_degrees()),
            "darctan2" => Real(num(0).atan2(num(1)).to_degrees()),
            "degtorad" => Real(num(0).to_radians()),
            "radtodeg" => Real(num(0).to_degrees()),
            "min" => args
                .into_iter()
                .reduce(|a, b| {
                    if b.real() < a.real() || a.real().is_nan() {
                        b
                    } else {
                        a
                    }
                })
                .unwrap_or(Undefined),
            "max" => args
                .into_iter()
                .reduce(|a, b| {
                    if b.real() > a.real() || a.real().is_nan() {
                        b
                    } else {
                        a
                    }
                })
                .unwrap_or(Undefined),
            "mean" => Real(args.iter().map(Value::real).sum::<f64>() / args.len() as f64),
            "clamp" => Real(num(0).max(num(1)).min(num(2))),
            "lerp" => Real(num(0) + (num(1) - num(0)) * num(2)),
            "angle_difference" => Real((num(0) - num(1) + 180.0).rem_euclid(360.0) - 180.0),
            "point_distance" => Real((num(2) - num(0)).hypot(num(3) - num(1))),
            "point_direction" => Real(
                (num(1) - num(3))
                    .atan2(num(2) - num(0))
                    .to_degrees()
                    .rem_euclid(360.0),
            ),
            "lengthdir_x" => Real(num(0) * num(1).to_radians().cos()),
            "lengthdir_y" => Real(-num(0) * num(1).to_radians().sin()),
            "math_set_epsilon" => {
                self.epsilon = num(0).max(0.0);
                Undefined
            }
            "math_get_epsilon" => Real(self.epsilon),
            "randomize" | "randomise" => {
                #[cfg(not(target_arch = "wasm32"))]
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|time| time.subsec_nanos() ^ time.as_secs() as u32)
                    .unwrap_or(0);
                #[cfg(target_arch = "wasm32")]
                let seed = self
                    .rng
                    .seed
                    .wrapping_mul(1_664_525)
                    .wrapping_add(1_013_904_223);
                self.rng.reseed(seed);
                Long(i64::from(seed))
            }
            "random_set_seed" => {
                self.rng.reseed(get(0).integer() as u32);
                Undefined
            }
            "random_get_seed" => Long(i64::from(self.rng.seed)),
            "random" => Real(self.rng.unit() * num(0)),
            "random_range" => {
                let min = num(0).min(num(1));
                let max = num(0).max(num(1));
                Real(min + self.rng.unit() * (max - min))
            }
            "irandom" => {
                let max = get(0)
                    .integer()
                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
                Long((i64::from(self.rng.next()) % (max.abs() + 1)) * if max < 0 { -1 } else { 1 })
            }
            "irandom_range" => {
                let a = i64::from(integer(0));
                let b = i64::from(integer(1));
                Long(a.min(b) + i64::from(self.rng.next()) % ((a - b).abs() + 1))
            }
            "choose" => {
                if args.is_empty() {
                    Undefined
                } else {
                    args[self.rng.next() as usize % args.len()].clone()
                }
            }
            "string" => {
                if args.len() <= 1 {
                    Text(Arc::from(text(0)))
                } else {
                    let mut out = text(0);
                    for (i, val) in args.iter().skip(1).enumerate() {
                        out = out.replace(&format!("{{{i}}}"), &val.to_string());
                    }
                    Text(Arc::from(out))
                }
            }
            "string_format" => {
                let width = integer(1).clamp(0, 1024) as usize;
                let precision = integer(2).clamp(0, 32) as usize;
                Text(Arc::from(format!("{:width$.precision$}", num(0))))
            }
            "string_length" => Int(text(0).chars().count() as i32),
            "string_hash_to_newline" => Text(Arc::from(text(0).replace('#', "\n"))),
            "string_byte_length" => Int(text(0).len() as i32),
            "string_lower" => Text(Arc::from(text(0).to_lowercase())),
            "string_upper" => Text(Arc::from(text(0).to_uppercase())),
            "string_trim" => Text(Arc::from(text(0).trim())),
            "chr" => Text(Arc::from(
                char::from_u32(integer(0) as u32)
                    .unwrap_or('\u{fffd}')
                    .to_string(),
            )),
            "ord" => Int(text(0).chars().next().unwrap_or('\0') as i32),
            "string_copy" => {
                let start = integer(1).max(1) as usize - 1;
                let length = integer(2).max(0) as usize;
                Text(Arc::from(
                    text(0).chars().skip(start).take(length).collect::<String>(),
                ))
            }
            "string_delete" => {
                let start = integer(1).max(1) as usize - 1;
                let end = start.saturating_add(integer(2).max(0) as usize);
                Text(Arc::from(
                    text(0)
                        .chars()
                        .enumerate()
                        .filter_map(|(index, ch)| (!(start..end).contains(&index)).then_some(ch))
                        .collect::<String>(),
                ))
            }
            "string_insert" => {
                let addition = text(0);
                let base = text(1);
                let index = integer(2).max(1) as usize - 1;
                let byte = base
                    .char_indices()
                    .nth(index)
                    .map(|p| p.0)
                    .unwrap_or(base.len());
                Text(Arc::from(format!(
                    "{}{}{}",
                    &base[..byte],
                    addition,
                    &base[byte..]
                )))
            }
            "string_char_at" | "string_ord_at" => {
                // GameMaker clamps indices <= 1 to the first character (1-indexed).
                let index = integer(1).max(1) as usize - 1;
                let ch = text(0).chars().nth(index);
                if name == "string_char_at" {
                    Text(Arc::from(ch.map(|ch| ch.to_string()).unwrap_or_default()))
                } else {
                    Int(ch.unwrap_or('\0') as i32)
                }
            }
            "string_pos" | "string_last_pos" => {
                let needle = text(0);
                let haystack = text(1);
                let found = if name == "string_pos" {
                    haystack.find(&needle)
                } else {
                    haystack.rfind(&needle)
                };
                Int(found
                    .map(|i| haystack[..i].chars().count() as i32 + 1)
                    .unwrap_or(0))
            }
            "string_replace" => Text(Arc::from(text(0).replacen(&text(1), &text(2), 1))),
            "string_replace_all" => Text(Arc::from(text(0).replace(&text(1), &text(2)))),
            "string_repeat" => {
                let string = text(0);
                let repeat = integer(1).max(0) as usize;
                if string.len().saturating_mul(repeat) > 16 * 1024 * 1024 {
                    return Err(Error::new("string_repeat output too large"));
                }
                Text(Arc::from(string.repeat(repeat)))
            }
            "string_starts_with" => Bool(text(0).starts_with(&text(1))),
            "string_ends_with" => Bool(text(0).ends_with(&text(1))),
            "string_concat" => Text(Arc::from(
                args.iter().map(Value::to_string).collect::<String>(),
            )),
            "string_split" => {
                let source = text(0);
                let delimiter = text(1);
                Value::array(
                    source
                        .split(&delimiter)
                        .filter(|part| !yes(2) || !part.is_empty())
                        .map(|part| Text(Arc::from(part)))
                        .collect(),
                )
            }
            "array_create" => {
                let length = usize::try_from(integer(0))
                    .ok()
                    .filter(|n| *n <= ARRAY_LIMIT)
                    .ok_or_else(|| Error::new("invalid array length"))?;
                Value::array(vec![args.get(1).cloned().unwrap_or(Int(0)); length])
            }
            "array_length" | "array_length_1d" | "array_height_2d" => {
                let Array(items) = get(0) else {
                    return Ok(Int(0));
                };
                let length = items.borrow().len();
                Int(length as i32)
            }
            "array_length_2d" => {
                let idx = get(1).integer();
                if let Ok(idx) = usize::try_from(idx) {
                    match array_get(&get(0), idx) {
                        Ok(Array(items)) => Int(items.borrow().len() as i32),
                        _ => Int(0),
                    }
                } else {
                    Int(0)
                }
            }
            "array_get" => array_get(&get(0), array_index(get(1).integer())?)?,
            "array_set" => {
                array_set(&get(0), array_index(get(1).integer())?, get(2))?;
                Undefined
            }
            "array_push" | "array_pop" | "array_shift" | "array_resize" | "array_delete" => {
                let Array(items) = get(0) else {
                    return Err(Error::new("expected array"));
                };
                let mut items = items.borrow_mut();
                match name {
                    "array_push" => {
                        if items.len().saturating_add(args.len().saturating_sub(1)) > ARRAY_LIMIT {
                            return Err(Error::new("array too large"));
                        }
                        items.extend(args.into_iter().skip(1));
                        Undefined
                    }
                    "array_pop" => items.pop().unwrap_or_default(),
                    "array_shift" if !items.is_empty() => items.remove(0),
                    "array_resize" => {
                        let length = array_index(get(1).integer())?;
                        items.resize(length, Int(0));
                        Undefined
                    }
                    "array_delete" => {
                        let len = items.len();
                        let raw_idx = get(1).integer();
                        let count = get(2).integer();
                        let resolved = if raw_idx < 0 {
                            (len as i64 + raw_idx).max(0) as usize
                        } else {
                            (raw_idx as usize).min(len)
                        };
                        if count >= 0 {
                            let start = resolved.min(len);
                            let end = start.saturating_add(count as usize).min(len);
                            items.drain(start..end);
                        } else if len > 0 {
                            let num = count.unsigned_abs() as usize;
                            let end = (resolved + 1).min(len);
                            let start = end.saturating_sub(num);
                            items.drain(start..end);
                        }
                        Undefined
                    }
                    _ => Undefined,
                }
            }
            "array_copy" => {
                let len = integer(4).max(0) as usize;
                let from = array_index(get(3).integer())?;
                let to = array_index(get(1).integer())?;
                if to.saturating_add(len) > ARRAY_LIMIT || from.saturating_add(len) > ARRAY_LIMIT {
                    return Err(Error::new("array copy too large"));
                }
                let source = get(2);
                let dest = get(0);
                let values = (from..from + len)
                    .map(|i| array_get(&source, i))
                    .collect::<Result<Vec<_>>>()?;
                for (i, value) in values.into_iter().enumerate() {
                    array_set(&dest, to + i, value)?;
                }
                Undefined
            }
            "ds_list_create" => Int(self.data.create(DataStructure::List(DsList::default()))?),
            "ds_map_create" => Int(self.data.create(DataStructure::Map(DsMap::default()))?),
            "ds_list_destroy" | "ds_map_destroy" => {
                self.data.destroy(integer(0));
                Undefined
            }
            "ds_exists" => Bool(matches!(
                (integer(1), self.data.entries.get(&integer(0))),
                (1, Some(DataStructure::Map(_)))
                    | (2, Some(DataStructure::List(_)))
                    | (3, Some(DataStructure::Stack(_)))
                    | (4, Some(DataStructure::Queue(_)))
                    | (5, Some(DataStructure::Grid { .. }))
                    | (6, Some(DataStructure::Priority(_)))
            )),
            "ds_priority_create" => Int(self.data.create(DataStructure::Priority(Vec::new()))?),
            "ds_priority_destroy" => {
                self.data.entries.remove(&integer(0));
                Undefined
            }
            "ds_priority_copy" => {
                let src = self.data.priority(integer(1))?.clone();
                *self.data.priority(integer(0))? = src;
                Undefined
            }
            "ds_priority_size"
            | "ds_priority_empty"
            | "ds_priority_clear"
            | "ds_priority_add"
            | "ds_priority_find_min"
            | "ds_priority_find_max"
            | "ds_priority_delete_min"
            | "ds_priority_delete_max"
            | "ds_priority_find_priority"
            | "ds_priority_change_priority"
            | "ds_priority_delete_value" => {
                let queue = self.data.priority(integer(0))?;
                match name {
                    "ds_priority_size" => Int(queue.len() as i32),
                    "ds_priority_empty" => Bool(queue.is_empty()),
                    "ds_priority_clear" => {
                        queue.clear();
                        Undefined
                    }
                    "ds_priority_add" => {
                        queue.push((get(1), num(2)));
                        Undefined
                    }
                    "ds_priority_find_priority"
                    | "ds_priority_change_priority"
                    | "ds_priority_delete_value" => {
                        let value = get(1);
                        let index = queue
                            .iter()
                            .position(|entry| entry.0.equal(&value, self.epsilon));
                        match (name, index) {
                            ("ds_priority_find_priority", Some(index)) => Real(queue[index].1),
                            ("ds_priority_change_priority", Some(index)) => {
                                queue[index].1 = num(2);
                                Undefined
                            }
                            ("ds_priority_delete_value", Some(index)) => {
                                queue.remove(index);
                                Undefined
                            }
                            _ => Undefined,
                        }
                    }
                    _ => {
                        let find_max = name.ends_with("_max");
                        let index = queue
                            .iter()
                            .enumerate()
                            .min_by(|a, b| {
                                let order = a.1.1.total_cmp(&b.1.1);
                                if find_max { order.reverse() } else { order }
                            })
                            .map(|(index, _)| index);
                        if let Some(index) = index {
                            if name.contains("_delete_") {
                                queue.remove(index).0
                            } else {
                                queue[index].0.clone()
                            }
                        } else {
                            Undefined
                        }
                    }
                }
            }
            "ds_list_add" => {
                self.data
                    .list(integer(0))?
                    .items
                    .extend(args.into_iter().skip(1));
                Undefined
            }
            "ds_list_size" => Int(self.data.list(integer(0))?.items.len() as i32),
            "ds_list_empty" => Bool(self.data.list(integer(0))?.items.is_empty()),
            "ds_list_clear" => {
                self.data.list(integer(0))?.clear();
                Undefined
            }
            "ds_list_find_value" => self
                .data
                .list(integer(0))?
                .items
                .get(integer(1) as usize)
                .cloned()
                .unwrap_or_default(),
            "ds_list_find_index" => Int(self
                .data
                .list(integer(0))?
                .items
                .iter()
                .position(|value| value.equal(&get(1), self.epsilon))
                .map(|x| x as i32)
                .unwrap_or(-1)),
            "ds_list_set"
            | "ds_list_set_pre"
            | "ds_list_set_post"
            | "ds_list_replace"
            | "ds_list_delete"
            | "ds_list_insert" => {
                let list = self.data.list(integer(0))?;
                let raw_idx = get(1).integer();
                let Ok(index) = usize::try_from(raw_idx) else {
                    return Ok(Undefined);
                };
                if index >= ARRAY_LIMIT {
                    return Ok(Undefined);
                }
                match name {
                    "ds_list_delete" if index < list.items.len() => {
                        list.remove_at(index);
                        Undefined
                    }
                    "ds_list_insert" if index <= list.items.len() => {
                        list.insert_at(index, get(2));
                        Undefined
                    }
                    "ds_list_set" | "ds_list_set_pre" | "ds_list_set_post" => {
                        if index >= list.items.len() {
                            list.items.resize(index + 1, Int(0));
                        }
                        let new_val = get(2);
                        let old_val = std::mem::replace(&mut list.items[index], new_val.clone());
                        if name == "ds_list_set_post" {
                            old_val
                        } else if name == "ds_list_set_pre" {
                            new_val
                        } else {
                            Undefined
                        }
                    }
                    "ds_list_replace" if index < list.items.len() => {
                        list.items[index] = get(2);
                        Undefined
                    }
                    _ => Undefined,
                }
            }
            "ds_list_mark_as_list" => {
                let list = self.data.list(integer(0))?;
                if let Ok(idx) = usize::try_from(integer(1)) {
                    list.mark_nested(idx, DsNested::List);
                }
                Undefined
            }
            "ds_list_mark_as_map" => {
                let list = self.data.list(integer(0))?;
                if let Ok(idx) = usize::try_from(integer(1)) {
                    list.mark_nested(idx, DsNested::Map);
                }
                Undefined
            }
            "ds_list_is_list" => {
                let list = self.data.list(integer(0))?;
                Bool(
                    usize::try_from(integer(1))
                        .is_ok_and(|idx| list.get_nested(idx) == DsNested::List),
                )
            }
            "ds_list_is_map" => {
                let list = self.data.list(integer(0))?;
                Bool(
                    usize::try_from(integer(1))
                        .is_ok_and(|idx| list.get_nested(idx) == DsNested::Map),
                )
            }
            "ds_list_write" => Text(Arc::from(serialize_ds_list(self.data.list(integer(0))?))),
            "ds_list_read" => {
                let list = self.data.list(integer(0))?;
                deserialize_ds_list(&text(1), list);
                Undefined
            }
            "ds_map_add"
            | "ds_map_replace"
            | "ds_map_set"
            | "ds_map_set_pre"
            | "ds_map_set_post"
            | "ds_map_add_list"
            | "ds_map_add_map"
            | "ds_map_replace_list"
            | "ds_map_replace_map"
            | "ds_map_is_list"
            | "ds_map_is_map"
            | "ds_map_delete"
            | "ds_map_find_value"
            | "ds_map_exists"
            | "ds_map_size"
            | "ds_map_empty"
            | "ds_map_clear"
            | "ds_map_find_first"
            | "ds_map_find_last"
            | "ds_map_find_next"
            | "ds_map_find_previous"
            | "ds_map_write"
            | "ds_map_read" => {
                let map = self.data.map(integer(0))?;
                match name {
                    "ds_map_size" => Int(map.len() as i32),
                    "ds_map_empty" => Bool(map.is_empty()),
                    "ds_map_clear" => {
                        map.clear();
                        Undefined
                    }
                    "ds_map_exists" => Bool(map.contains(&get(1))),
                    "ds_map_find_value" => map.get(&get(1)).cloned().unwrap_or_default(),
                    "ds_map_find_first" => map.first_key().unwrap_or_default(),
                    "ds_map_find_last" => map.last_key().unwrap_or_default(),
                    "ds_map_find_next" => map.next_key(&get(1)).unwrap_or_default(),
                    "ds_map_find_previous" => map.prev_key(&get(1)).unwrap_or_default(),
                    "ds_map_delete" => {
                        map.delete(&get(1));
                        Undefined
                    }
                    "ds_map_is_list" => Bool(map.get_nested(&get(1)) == DsNested::List),
                    "ds_map_is_map" => Bool(map.get_nested(&get(1)) == DsNested::Map),
                    "ds_map_add" => Bool(map.add_nested(get(1), get(2), DsNested::None)),
                    "ds_map_add_list" => Bool(map.add_nested(get(1), get(2), DsNested::List)),
                    "ds_map_add_map" => Bool(map.add_nested(get(1), get(2), DsNested::Map)),
                    "ds_map_replace_list" => {
                        map.set_nested(get(1), get(2), DsNested::List);
                        Bool(true)
                    }
                    "ds_map_replace_map" => {
                        map.set_nested(get(1), get(2), DsNested::Map);
                        Bool(true)
                    }
                    "ds_map_set_post" => map.set(get(1), get(2)).unwrap_or_default(),
                    "ds_map_set_pre" => {
                        let val = get(2);
                        map.set(get(1), val.clone());
                        val
                    }
                    "ds_map_write" => Text(Arc::from(serialize_ds_map(map))),
                    "ds_map_read" => {
                        deserialize_ds_map(&text(1), map);
                        Undefined
                    }
                    _ => {
                        map.set(get(1), get(2));
                        Bool(true)
                    }
                }
            }
            "ds_map_secure_save" => {
                let json = self.data.map_to_json(integer(0))?.to_string();
                let ok = self
                    .world
                    .file_path(&text(1))
                    .is_some_and(|p| crate::vfs::write(p, json.as_bytes()).is_ok());
                Bool(ok)
            }
            "ds_map_secure_load" => {
                let Some(path) = self.world.read_path(&text(0)) else {
                    return Ok(Int(-1));
                };
                let Ok(content) = crate::vfs::read_to_string(path) else {
                    return Ok(Int(-1));
                };
                match serde_json::from_str::<serde_json::Value>(&content) {
                    Ok(parsed) => self.json_value(parsed, true)?,
                    Err(_) => Int(-1),
                }
            }
            "variable_global_exists" => Bool(self.globals.contains_key(text(0).as_str())),
            "variable_global_get" => self
                .globals
                .get(text(0).as_str())
                .cloned()
                .unwrap_or_default(),
            "variable_global_set" => {
                self.globals.insert(Arc::from(text(0)), get(1));
                Undefined
            }
            "variable_instance_get" | "variable_struct_get" | "struct_get" => {
                let Ok(receiver) = self.resolve_receiver(&get(0), context) else {
                    return Ok(Undefined);
                };
                self.get_member(&receiver, &text(1)).unwrap_or_default()
            }
            "variable_instance_set" | "variable_struct_set" | "struct_set" => {
                if let Ok(receiver) = self.resolve_receiver(&get(0), context) {
                    self.set_member(&receiver, Arc::from(text(1)), get(2))?;
                }
                Undefined
            }
            "variable_instance_exists" | "variable_struct_exists" | "struct_exists" => Bool(
                self.resolve_receiver(&get(0), context)
                    .ok()
                    .and_then(|receiver| self.get_member(&receiver, &text(1)))
                    .is_some(),
            ),
            "variable_struct_get_names" | "struct_get_names" => {
                let Value::Struct(fields) = get(0) else {
                    return Err(Error::new("expected struct"));
                };
                let mut keys = fields.borrow().keys().cloned().collect::<Vec<_>>();
                keys.sort_unstable();
                Value::array(keys.into_iter().map(Text).collect())
            }
            "variable_struct_remove" | "struct_remove" => {
                let Value::Struct(fields) = get(0) else {
                    return Err(Error::new("expected struct"));
                };
                fields.borrow_mut().remove(text(1).as_str());
                Undefined
            }
            "asset_get_index" => Int(self
                .world
                .assets
                .names
                .get(text(0).as_str())
                .copied()
                .unwrap_or(-1)),
            "object_exists" => Bool(self.world.assets.objects.get(integer(0) as usize).is_some()),
            "object_get_name" => self
                .world
                .assets
                .objects
                .get(integer(0) as usize)
                .map(|object| Text(object.name.clone()))
                .unwrap_or(Undefined),
            "object_get_parent" => Int(self
                .world
                .assets
                .objects
                .get(integer(0) as usize)
                .map(|object| object.parent.max(-1))
                .unwrap_or(-1)),
            "object_get_sprite" => Int(self
                .world
                .assets
                .objects
                .get(integer(0) as usize)
                .map(|object| object.sprite)
                .unwrap_or(-1)),
            "object_is_ancestor" => {
                Bool(self.world.is_a(integer(0), integer(1)) && integer(0) != integer(1))
            }
            "object_get_visible" => Bool(
                self.world
                    .assets
                    .objects
                    .get(integer(0) as usize)
                    .is_some_and(|o| o.visible),
            ),
            "object_get_solid" => Bool(
                self.world
                    .assets
                    .objects
                    .get(integer(0) as usize)
                    .is_some_and(|o| o.solid),
            ),
            "object_get_persistent" => Bool(
                self.world
                    .assets
                    .objects
                    .get(integer(0) as usize)
                    .is_some_and(|o| o.persistent),
            ),
            "object_get_depth" => Int(self
                .world
                .assets
                .objects
                .get(integer(0) as usize)
                .map(|o| o.depth)
                .unwrap_or(0)),
            "object_get_mask" => Int(self
                .world
                .assets
                .objects
                .get(integer(0) as usize)
                .map(|o| o.mask)
                .unwrap_or(-1)),
            "object_set_sprite" => {
                if let Some(obj) = self.world.assets.objects.get_mut(integer(0) as usize) {
                    obj.sprite = integer(1);
                }
                Undefined
            }
            "object_set_solid" => {
                if let Some(obj) = self.world.assets.objects.get_mut(integer(0) as usize) {
                    obj.solid = yes(1);
                }
                Undefined
            }
            "object_set_visible" => {
                if let Some(obj) = self.world.assets.objects.get_mut(integer(0) as usize) {
                    obj.visible = yes(1);
                }
                Undefined
            }
            "object_set_persistent" => {
                if let Some(obj) = self.world.assets.objects.get_mut(integer(0) as usize) {
                    obj.persistent = yes(1);
                }
                Undefined
            }
            "object_set_depth" => {
                if let Some(obj) = self.world.assets.objects.get_mut(integer(0) as usize) {
                    obj.depth = integer(1);
                }
                Undefined
            }
            "object_set_mask" => {
                if let Some(obj) = self.world.assets.objects.get_mut(integer(0) as usize) {
                    obj.mask = integer(1);
                }
                Undefined
            }
            "background_exists" => Bool(self.world.assets.graphics.background(integer(0)).is_some()),
            "background_get_name" | "tileset_get_name" => Text(
                self.world
                    .assets
                    .background_names
                    .get(integer(0) as usize)
                    .cloned()
                    .unwrap_or_else(|| Arc::from("")),
            ),
            "background_get_width" => Int(self
                .world
                .assets
                .graphics
                .background_size(integer(0))
                .map(|s| s[0] as i32)
                .unwrap_or(0)),
            "background_get_height" => Int(self
                .world
                .assets
                .graphics
                .background_size(integer(0))
                .map(|s| s[1] as i32)
                .unwrap_or(0)),
            "script_get_name" => {
                let raw = integer(0);
                let idx = if self.program.info.legacy_scripts() {
                    raw
                } else {
                    raw.saturating_sub(10_000)
                };
                if let Some(name) = self.world.assets.script_names.get(idx as usize) {
                    Text(name.clone())
                } else if let Value::Function(code) = get(0) {
                    Text(
                        self.program
                            .codes
                            .get(code)
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| Arc::from("")),
                    )
                } else {
                    Text(Arc::from(""))
                }
            }
            "shader_exists" => Bool(
                integer(0) >= 0
                    && self
                        .world
                        .assets
                        .shader_names
                        .get(integer(0) as usize)
                        .is_some(),
            ),
            "shader_get_name" => Text(
                self.world
                    .assets
                    .shader_names
                    .get(integer(0) as usize)
                    .cloned()
                    .unwrap_or_else(|| Arc::from("")),
            ),
            "timeline_exists" => Bool(
                self.world
                    .assets
                    .timeline_names
                    .get(integer(0) as usize)
                    .is_some(),
            ),
            "timeline_get_name" => Text(
                self.world
                    .assets
                    .timeline_names
                    .get(integer(0) as usize)
                    .cloned()
                    .unwrap_or_else(|| Arc::from("")),
            ),
            "sprite_add" => {
                let Some(path) = self.world.read_path(&text(0)) else {
                    return Ok(Int(-1));
                };
                let Ok(bytes) = crate::vfs::read(path) else {
                    return Ok(Int(-1));
                };
                Int(self.world.assets.graphics.add_sprite_from_png(
                    &bytes,
                    integer(1),
                    yes(2),
                    yes(3),
                    [num(4), num(5)],
                )?)
            }
            "sprite_replace" => {
                let target = integer(0);
                if let Some(path) = self.world.read_path(&text(1)) {
                    if let Ok(bytes) = crate::vfs::read(path) {
                        if let Ok(tmp) = self.world.assets.graphics.add_sprite_from_png(
                            &bytes,
                            integer(2),
                            yes(3),
                            yes(4),
                            [num(5), num(6)],
                        ) {
                            self.world.assets.graphics.assign_sprite(target, tmp)?;
                            self.world.assets.graphics.delete_sprite(tmp);
                        }
                    }
                }
                Undefined
            }
            "sprite_assign" => {
                self.world
                    .assets
                    .graphics
                    .assign_sprite(integer(0), integer(1))?;
                Undefined
            }
            "sprite_merge" => {
                self.world
                    .assets
                    .graphics
                    .merge_sprites(integer(0), integer(1))?;
                Undefined
            }
            "sprite_set_speed" => {
                let _ = self
                    .world
                    .assets
                    .graphics
                    .set_sprite_speed(integer(0), num(1), integer(2) != 0);
                Undefined
            }
            "sprite_set_bbox_mode" => {
                self.world
                    .assets
                    .graphics
                    .set_sprite_bbox_mode(integer(0), integer(1).max(0) as u32);
                Undefined
            }
            "sprite_collision_mask" | "sprite_flush" => Undefined,
            "sprite_prefetch" => Int(0),
            "sprite_save" => {
                let spr_id = integer(0);
                let frame = num(1);
                if let (Some(path), Some(spr)) = (
                    self.world.file_path(&text(2)),
                    self.world.assets.graphics.sprite(spr_id),
                ) {
                    let [w, h] = spr.size;
                    if let Ok(mut canvas) = crate::graphics::Canvas::new(w.max(1), h.max(1)) {
                        let mut draw = default_sprite_draw(spr.origin);
                        draw.id = spr_id;
                        draw.frame = frame;
                        if self.world.assets.graphics.draw(&mut canvas, &draw).is_ok() {
                            let mut png = Vec::new();
                            if canvas.write_png(&mut png).is_ok() {
                                let _ = crate::vfs::write(path, &png);
                            }
                        }
                    }
                }
                Undefined
            }
            "sprite_create_from_surface" => {
                let Some(surface) = self.world.surface(integer(0)) else {
                    return Ok(Int(-1));
                };
                let Ok(image) = surface.crop(
                    [integer(1), integer(2), integer(3), integer(4)],
                    yes(5),
                    yes(6),
                ) else {
                    return Ok(Int(-1));
                };
                Int(self
                    .world
                    .assets
                    .graphics
                    .new_sprite(image, [num(7), num(8)])?)
            }
            "sprite_delete" => Bool(self.world.assets.graphics.delete_sprite(integer(0))),
            "sprite_set_offset" => {
                self.world
                    .assets
                    .graphics
                    .sprite_origin(integer(0), [num(1), num(2)])?;
                Undefined
            }
            "sprite_exists"
            | "sprite_get_name"
            | "sprite_get_width"
            | "sprite_get_height"
            | "sprite_get_xoffset"
            | "sprite_get_yoffset"
            | "sprite_get_number"
            | "sprite_get_speed"
            | "sprite_get_speed_type" => {
                let sprite = self.world.assets.graphics.sprite(integer(0));
                if name == "sprite_exists" {
                    return Ok(Bool(sprite.is_some()));
                }
                let Some(sprite) = sprite else {
                    return Ok(match name {
                        "sprite_get_name" => Text(Arc::from("<undefined>")),
                        "sprite_get_xoffset" | "sprite_get_yoffset" | "sprite_get_speed" => {
                            Real(0.0)
                        }
                        _ => Int(0),
                    });
                };
                match name {
                    "sprite_get_name" => Text(sprite.name.clone()),
                    "sprite_get_width" => Int(sprite.size[0] as i32),
                    "sprite_get_height" => Int(sprite.size[1] as i32),
                    "sprite_get_xoffset" => Real(sprite.origin[0]),
                    "sprite_get_yoffset" => Real(sprite.origin[1]),
                    "sprite_get_number" => Int(sprite.frames.len() as i32),
                    "sprite_get_speed" => Real(sprite.speed.map(|value| value.0).unwrap_or(1.0)),
                    _ => Int(i32::from(sprite.speed.is_some_and(|value| value.1))),
                }
            }
            "instance_exists" => Bool(if selector_arg(0) == -1 {
                id.is_some()
            } else {
                self.world.has_any_for_selector(selector_arg(0))
            }),
            "instance_number" => Int(self.world.count_for_selector(selector_arg(0)) as i32),
            "instance_find" => Int(self
                .world
                .select(selector_arg(0))
                .get(integer(1) as usize)
                .copied()
                .unwrap_or(-4)),
            "instance_id_get" => Int(self
                .world
                .select(-3)
                .get(integer(0) as usize)
                .copied()
                .unwrap_or(-4)),
            "instance_create" => Int(self.spawn(num(0), num(1), integer(2), None, depth)?),
            "instance_create_depth" => {
                let var_struct = match get(4) {
                    Value::Struct(s) => Some(s),
                    _ => None,
                };
                Int(self.spawn_with_vars(
                    num(0),
                    num(1),
                    integer(3),
                    Some((-1, integer(2))),
                    var_struct,
                    depth,
                )?)
            }
            "instance_create_layer" => {
                let layer = self.world.layers.iter().find(|layer| {
                    layer.id == integer(2) || matches!(get(2), Text(name) if name.eq_ignore_ascii_case(&layer.name))
                });
                let layer = layer
                    .map(|layer| (layer.id, layer.depth))
                    .ok_or_else(|| Error::new(format!("unknown layer {}", text(2))))?;
                let var_struct = match get(4) {
                    Value::Struct(s) => Some(s),
                    _ => None,
                };
                Int(self.spawn_with_vars(
                    num(0),
                    num(1),
                    integer(3),
                    Some(layer),
                    var_struct,
                    depth,
                )?)
            }
            "instance_destroy" => {
                let targets = if args.is_empty() {
                    id.into_iter().collect()
                } else {
                    self.world.select(selector_arg(0))
                };
                for id in targets {
                    self.destroy_instance(id, args.len() < 2 || yes(1), depth)?;
                }
                Undefined
            }
            "event_perform" | "event_user" => {
                if let Some(id) = id {
                    let other = match context.other {
                        Receiver::Instance(other) => other,
                        _ => id,
                    };
                    let (kind, subtype) = if name == "event_user" {
                        (7, (integer(0) as u32).wrapping_add(10))
                    } else {
                        (integer(0) as u32, integer(1) as u32)
                    };
                    self.dispatch(id, other, kind, subtype, depth)?;
                }
                Undefined
            }
            "event_inherited" => {
                if let Some((object, kind, subtype)) = context.event {
                    let parent = self.world.assets.objects[object].parent;
                    self.dispatch_from(context.clone(), parent, kind, subtype, depth)?;
                }
                Undefined
            }
            "alarm_get" => {
                let idx = array_index(get(0).integer())?;
                Int(id
                    .and_then(|id| self.world.instances.get(&id))
                    .map(|inst| inst.get_alarm(idx))
                    .unwrap_or(-1))
            }
            "alarm_set" => {
                let idx = array_index(get(0).integer())?;
                if let Some(inst) = id.and_then(|id| self.world.instances.get_mut(&id)) {
                    inst.set_alarm(idx, integer(1));
                }
                Undefined
            }
            "room_set_width" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.width = integer(1).max(1) as u32;
                }
                Undefined
            }
            "room_set_height" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.height = integer(1).max(1) as u32;
                }
                Undefined
            }
            "room_set_background_color" | "room_set_background_colour" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.color = Color(integer(1) as u32);
                }
                Undefined
            }
            "room_set_persistent" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.persistent = yes(1);
                }
                Undefined
            }
            "room_goto" => {
                self.world.next_room = Some(integer(0));
                Undefined
            }
            "room_restart" => {
                self.world.next_room = Some(self.world.room);
                Undefined
            }
            "room_get_name" => {
                let id = integer(0);
                if id == -31337 {
                    Text(runtime_provenance_notice())
                } else {
                    self.world
                        .assets
                        .rooms
                        .get(id as usize)
                        .map(|room| Text(room.name.clone()))
                        .unwrap_or(Undefined)
                }
            }
            "room_exists" => Bool(self.world.assets.rooms.get(integer(0) as usize).is_some()),
            "room_get_camera" => {
                let room_id = integer(0);
                let view = integer(1) as usize;
                Int(if room_id == self.world.room {
                    self.world.view_camera(view)
                } else {
                    -1
                })
            }
            "room_set_camera" => {
                if integer(0) == self.world.room {
                    self.world
                        .set_view_camera(integer(1) as usize, integer(2))?;
                }
                Undefined
            }
            "room_next" | "room_previous" | "room_goto_next" | "room_goto_previous" => {
                let order = &self.program.info.room_order;
                let goto = name.starts_with("room_goto_");
                let current = if goto { self.world.room } else { integer(0) };
                let next = order
                    .iter()
                    .position(|room| *room == current)
                    .and_then(|index| {
                        if name.ends_with("next") {
                            order.get(index + 1)
                        } else {
                            index.checked_sub(1).and_then(|i| order.get(i))
                        }
                    })
                    .copied()
                    .unwrap_or(-1);
                if goto && next != -1 {
                    self.world.next_room = Some(next);
                }
                Int(next)
            }
            "game_change" => {
                self.request_game_change(&text(0), &text(1))?;
                Undefined
            }
            "game_end" => {
                self.world.ended = true;
                Undefined
            }
            "game_get_speed" => Real(if integer(0) == 1 {
                1_000_000.0 / self.world.fps
            } else {
                self.world.fps
            }),
            "game_set_speed" => {
                let speed = if integer(1) == 1 {
                    1_000_000.0 / num(0)
                } else {
                    num(0)
                };
                self.world.set_builtin_var("room_speed", &Real(speed))?;
                Undefined
            }
            "get_timer" => Long((self.world.ticks as f64 * 1_000_000.0 / self.world.fps) as i64),
            "os_get_language" | "os_get_region" => {
                let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
                    .into_iter()
                    .find_map(|key| std::env::var(key).ok().filter(|locale| !locale.is_empty()))
                    .unwrap_or_else(|| "en_US".to_owned());
                let code = locale.split(['.', '@']).next().unwrap_or("en_US");
                let (language, region) = code.split_once(['_', '-']).unwrap_or((code, "US"));
                if name.ends_with("language") {
                    Text(Arc::from(if language.len() >= 2 && language != "POSIX" {
                        language
                    } else {
                        "en"
                    }))
                } else {
                    Text(Arc::from(region))
                }
            }
            "parameter_count" => Int(self.world.launch_args.len() as i32),
            "parameter_string" => {
                let idx = integer(0);
                let text = if idx == 0 {
                    if self.program.info.name.is_empty() {
                        "gmvm"
                    } else {
                        self.program.info.name.as_ref()
                    }
                } else if idx > 0 {
                    self.world
                        .launch_args
                        .get((idx - 1) as usize)
                        .map(String::as_str)
                        .unwrap_or_default()
                } else {
                    ""
                };
                Text(Arc::from(text))
            }
            "gamepad_is_supported" => Bool(self.world.pads.available),
            "gamepad_get_device_count" => Int(self.world.pads.slots()),
            "gamepad_is_connected" => Bool(self.world.pads.connected(integer(0))),
            "gamepad_get_description" => Text(Arc::from(self.world.pads.name(integer(0)))),
            "gamepad_get_guid" => Text(Arc::from(if self.world.pads.connected(integer(0)) {
                "03000000000000000000000000000000"
            } else {
                "none"
            })),
            "gamepad_test_mapping" => Bool(true),
            "gamepad_button_count" => Int(if self.world.pads.connected(integer(0)) {
                16
            } else {
                0
            }),
            "gamepad_axis_count" => Int(if self.world.pads.connected(integer(0)) {
                4
            } else {
                0
            }),
            "gamepad_hat_count" => Int(0),
            "gamepad_hat_value" => Int(0),
            "gamepad_axis_value" | "gamepad_button_value" => {
                Real(self.world.pads.value(integer(0), integer(1)))
            }
            "gamepad_button_check" => Bool(self.world.pads.check(integer(0), integer(1), 0)),
            "gamepad_button_check_pressed" => {
                Bool(self.world.pads.check(integer(0), integer(1), 1))
            }
            "gamepad_button_check_released" => {
                Bool(self.world.pads.check(integer(0), integer(1), -1))
            }
            "gamepad_get_button_threshold" => Real(self.world.pads.threshold(integer(0))),
            "gamepad_set_button_threshold" => {
                self.world.pads.set_threshold(integer(0), num(1));
                Undefined
            }
            "gamepad_get_axis_deadzone" => Real(self.world.pads.deadzone(integer(0))),
            "gamepad_set_axis_deadzone" => {
                self.world.pads.set_deadzone(integer(0), num(1));
                Undefined
            }
            "keyboard_check" => Bool(self.world.input.check(integer(0), 5)),
            "keyboard_check_pressed" => Bool(self.world.input.check(integer(0), 9)),
            "keyboard_check_released" => Bool(self.world.input.check(integer(0), 10)),
            "keyboard_key_press" | "keyboard_key_release" => {
                self.world.input.key(integer(0), name.ends_with("press"));
                Undefined
            }
            "place_meeting" | "instance_place" | "place_free" | "place_empty" => {
                let selector = if args.len() > 2 { selector_arg(2) } else { -3 };
                let hit = id.and_then(|id| {
                    self.world.instance_collision(
                        id,
                        [num(0), num(1)],
                        selector,
                        name == "place_free",
                    )
                });
                match name {
                    "instance_place" => Int(hit.unwrap_or(-4)),
                    "place_meeting" => Bool(hit.is_some()),
                    _ => Bool(hit.is_none()),
                }
            }
            "collision_rectangle"
            | "collision_point"
            | "position_meeting"
            | "instance_position" => {
                let (shape, selector, precise, exclude) = if name == "collision_rectangle" {
                    (
                        CollisionShape::Rect([
                            num(0).min(num(2)),
                            num(1).min(num(3)),
                            num(0).max(num(2)) + 1.0,
                            num(1).max(num(3)) + 1.0,
                        ]),
                        selector_arg(4),
                        yes(5),
                        if yes(6) { id } else { None },
                    )
                } else if name == "collision_point" {
                    (
                        CollisionShape::Point([num(0), num(1)]),
                        selector_arg(2),
                        yes(3),
                        if yes(4) { id } else { None },
                    )
                } else {
                    (
                        CollisionShape::Point([num(0), num(1)]),
                        selector_arg(2),
                        true,
                        None,
                    )
                };
                let hit = self
                    .world
                    .collision_shape(shape, selector, exclude, precise);
                if name == "position_meeting" {
                    Bool(hit.is_some())
                } else {
                    Int(hit.unwrap_or(-4))
                }
            }
            "ini_open" | "ini_open_from_string" => {
                if let Some(open) = self.ini.as_ref() {
                    open.close()?;
                }
                self.ini = Some(if name == "ini_open_from_string" {
                    crate::ini::Ini::from_string(&text(0))
                } else {
                    let file = text(0);
                    let path = self.world.file_path(&file).ok_or_else(|| {
                        Error::new(format!("INI path outside the game folder: {file}"))
                    })?;
                    let fallback = self.world.read_path(&file);
                    crate::ini::Ini::open_with_fallback(path, fallback)?
                });
                Undefined
            }
            "ini_close" => {
                let output = self
                    .ini
                    .as_ref()
                    .map(|ini| ini.close())
                    .transpose()?
                    .unwrap_or_default();
                self.ini = None;
                Text(Arc::from(output))
            }
            "ini_read_string" | "ini_read_real" | "ini_key_exists" | "ini_section_exists"
            | "ini_write_string" | "ini_write_real" | "ini_key_delete" | "ini_section_delete" => {
                let ini = self
                    .ini
                    .as_mut()
                    .ok_or_else(|| Error::new("INI file is not open"))?;
                match name {
                    "ini_read_string" => ini
                        .read(&text(0), &text(1))
                        .map(|value| Text(Arc::from(value)))
                        .unwrap_or_else(|| get(2)),
                    "ini_read_real" => ini
                        .read(&text(0), &text(1))
                        .and_then(|value| value.parse::<f64>().ok())
                        .map(Real)
                        .unwrap_or_else(|| get(2)),
                    "ini_key_exists" => Bool(ini.read(&text(0), &text(1)).is_some()),
                    "ini_section_exists" => Bool(ini.has_section(&text(0))),
                    "ini_key_delete" => {
                        ini.delete_key(&text(0), &text(1));
                        Undefined
                    }
                    "ini_section_delete" => {
                        ini.delete_section(&text(0));
                        Undefined
                    }
                    _ => {
                        ini.write(text(0), text(1), text(2))?;
                        Undefined
                    }
                }
            }
            "file_text_open_read" | "file_text_open_write" | "file_text_open_append" => {
                let mode = name.rsplit('_').next().unwrap_or("read");
                let path = if mode == "read" {
                    self.world.read_path(&text(0))
                } else {
                    let dst = self.world.file_path(&text(0));
                    if mode == "append" {
                        if let Some(ref dst_path) = dst {
                            if !crate::vfs::is_file(dst_path) {
                                if let Some(src_path) = self.world.read_path(&text(0)) {
                                    let _ = crate::vfs::copy(&src_path, dst_path);
                                }
                            }
                        }
                    }
                    dst
                };
                Int(path.map(|path| self.files.open(&path, mode)).unwrap_or(-1))
            }
            "file_text_close" => {
                self.files.close(integer(0))?;
                Undefined
            }
            "file_text_read_string" | "file_text_readln" => Text(Arc::from(
                self.files.read(integer(0), name == "file_text_readln")?,
            )),
            "file_text_read_real" => Real(
                self.files
                    .read(integer(0), false)?
                    .trim()
                    .parse()
                    .unwrap_or_default(),
            ),
            "file_text_eof" => Bool(self.files.peek(integer(0))?.is_none()),
            "file_text_eoln" => Bool(
                self.files
                    .peek(integer(0))?
                    .is_none_or(|b| matches!(b, b'\r' | b'\n')),
            ),
            "file_text_write_real" | "file_text_write_string" => {
                self.files.write(integer(0), text(1).as_bytes())?;
                Undefined
            }
            "file_text_writeln" => {
                self.files.write(integer(0), b"\n")?;
                Undefined
            }
            "buffer_create" => {
                Int(self
                    .buffers
                    .create(integer(0) as usize, integer(1), integer(2) as usize)?)
            }
            "buffer_load" => {
                let Some(path) = self.world.read_path(&text(0)) else {
                    return Ok(Int(-1));
                };
                match crate::vfs::read(path) {
                    Ok(bytes) => Int(self.buffers.loaded(bytes)?),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Int(-1),
                    Err(err) => return Err(err.into()),
                }
            }
            "buffer_exists" => Bool(self.buffers.exists(integer(0))),
            "buffer_delete" => {
                self.buffers.remove(integer(0));
                Undefined
            }
            "buffer_get_size" => Int(self.buffers.get(integer(0))?.bytes.len() as i32),
            "buffer_get_used_size" => Int(self.buffers.get(integer(0))?.used as i32),
            "buffer_tell" => Int(self.buffers.get(integer(0))?.position as i32),
            "buffer_seek" => {
                self.buffers
                    .get(integer(0))?
                    .seek(integer(1), get(2).integer())?;
                Undefined
            }
            "buffer_read" => self.buffers.get(integer(0))?.read(integer(1), None)?,
            "buffer_peek" => self
                .buffers
                .get(integer(0))?
                .read(integer(2), Some(integer(1) as usize))?,
            "buffer_write" => {
                self.buffers
                    .get(integer(0))?
                    .write(integer(1), get(2), None)?;
                Undefined
            }
            "buffer_poke" => {
                self.buffers.get(integer(0))?.write(
                    integer(2),
                    get(3),
                    Some(integer(1) as usize),
                )?;
                Undefined
            }
            "buffer_copy" => {
                let length = usize::try_from(integer(2))
                    .ok()
                    .filter(|n| *n <= 64 * 1024 * 1024)
                    .ok_or_else(|| Error::new("invalid buffer copy length"))?;
                let mut bytes = vec![0; length];
                self.buffers
                    .get(integer(0))?
                    .copy_out(integer(1) as usize, &mut bytes)?;
                self.buffers
                    .get(integer(3))?
                    .copy_in(integer(4) as usize, &bytes)?;
                Undefined
            }
            "buffer_save" => {
                let path = self
                    .world
                    .file_path(&text(1))
                    .ok_or_else(|| Error::new("buffer path outside the game folder"))?;
                let bytes = &self.buffers.get(integer(0))?.bytes;
                crate::vfs::write(path, bytes)?;
                Undefined
            }
            "json_decode" | "json_parse" => {
                let parsed: serde_json::Value = serde_json::from_str(&text(0))
                    .map_err(|err| Error::new(format!("invalid JSON: {err}")))?;
                if name == "json_decode" && !parsed.is_object() {
                    let nested = if parsed.is_array() {
                        DsNested::List
                    } else {
                        DsNested::None
                    };
                    let item = self.json_value(parsed, true)?;
                    Int(self.data.create(DataStructure::Map(DsMap::from_pairs([(
                        Text(Arc::from("default")),
                        item,
                        nested,
                    )])))?)
                } else {
                    self.json_value(parsed, name == "json_decode")?
                }
            }
            "file_exists" => Bool(self.world.read_path(&text(0)).is_some()),
            "directory_exists" => Bool(self.world.dir_exists(&text(0))),
            "filename_name" | "filename_ext" | "filename_dir" => {
                let input = text(0);
                let path = std::path::Path::new(&input);
                let item = match name {
                    "filename_name" => path
                        .file_name()
                        .and_then(|part| part.to_str())
                        .unwrap_or_default()
                        .to_string(),
                    "filename_ext" => path
                        .extension()
                        .and_then(|part| part.to_str())
                        .map(|part| format!(".{part}"))
                        .unwrap_or_default(),
                    _ => path
                        .parent()
                        .and_then(std::path::Path::to_str)
                        .unwrap_or_default()
                        .to_string(),
                };
                Text(Arc::from(item))
            }
            "draw_set_color" | "draw_set_colour" => {
                self.world.color = Color(integer(0) as u32);
                Undefined
            }
            "draw_get_color" | "draw_get_colour" => Int(self.world.color.0 as i32),
            "draw_set_alpha" => {
                self.world.alpha = num(0).clamp(0.0, 1.0);
                Undefined
            }
            "draw_get_alpha" => Real(self.world.alpha),
            "draw_clear" | "draw_clear_alpha" => {
                self.world.paint_clear(
                    Color(integer(0) as u32),
                    if args.len() > 1 { num(1) } else { 1.0 },
                );
                Undefined
            }
            "draw_point" | "draw_line" | "draw_rectangle" | "draw_circle" => {
                let a = [num(0), num(1)];
                let b = [num(2), num(3)];
                let (color, alpha) = (self.world.color, self.world.alpha);
                if name == "draw_rectangle" {
                    let outline = yes(4);
                    let lo = [a[0].min(b[0]), a[1].min(b[1])];
                    let hi = if outline {
                        [a[0].max(b[0]), a[1].max(b[1])]
                    } else {
                        [a[0].max(b[0]) + 1.0, a[1].max(b[1]) + 1.0]
                    };
                    if !outline {
                        self.world
                            .paint_rectangle_filled(lo, hi, [color.rgba(alpha); 4])?;
                    } else if let Some(canvas) = self.world.canvas_target() {
                        canvas.rectangle(lo, hi, true, color, alpha);
                    }
                } else if name == "draw_circle" && !yes(3) {
                    self.world
                        .paint_circle_filled(a, num(2), [color.rgba(alpha); 2])?;
                } else if let Some(canvas) = self.world.canvas_target() {
                    match name {
                        "draw_point" => canvas.line(a, a, color, alpha),
                        "draw_line" => canvas.line(a, b, color, alpha),
                        _ => canvas.circle(a, num(2), yes(3), color, alpha),
                    }
                }
                Undefined
            }
            "draw_line_color"
            | "draw_line_colour"
            | "draw_line_width"
            | "draw_line_width_color"
            | "draw_line_width_colour"
            | "draw_circle_color"
            | "draw_circle_colour"
            | "draw_rectangle_color"
            | "draw_rectangle_colour"
            | "draw_triangle"
            | "draw_triangle_color"
            | "draw_triangle_colour" => {
                let alpha = self.world.alpha;
                let base = self.world.color.rgba(alpha);
                let color = |i| Color(integer(i) as u32).rgba(alpha);
                let from = [num(0), num(1)];
                let to = [num(2), num(3)];
                if matches!(name, "draw_circle_color" | "draw_circle_colour") && !yes(5) {
                    self.world
                        .paint_circle_filled(from, num(2), [color(3), color(4)])?;
                    return Ok(Undefined);
                }
                if matches!(name, "draw_rectangle_color" | "draw_rectangle_colour") && !yes(8) {
                    let [l, t] = [from[0].min(to[0]), from[1].min(to[1])];
                    let [r, b] = [from[0].max(to[0]) + 1.0, from[1].max(to[1]) + 1.0];
                    self.world.paint_rectangle_filled(
                        [l, t],
                        [r, b],
                        [color(4), color(5), color(6), color(7)],
                    )?;
                    return Ok(Undefined);
                }
                if let Some(canvas) = self.world.canvas_target() {
                    match name {
                        "draw_line_color" | "draw_line_colour" => {
                            canvas.line_color(from, to, [color(4), color(5)]);
                        }
                        "draw_line_width" | "draw_line_width_color" | "draw_line_width_colour" => {
                            let [dx, dy] = [to[0] - from[0], to[1] - from[1]];
                            let length = dx.hypot(dy);
                            let width = num(4);
                            let half = width / 2.0;
                            if half > 0.0 && length > 0.0 {
                                let colors = if name == "draw_line_width" {
                                    [base; 2]
                                } else {
                                    [color(5), color(6)]
                                };
                                if width <= 1.0 {
                                    canvas.line_color(from, to, colors);
                                } else {
                                    let x = -dy * half / length;
                                    let y = dx * half / length;
                                    canvas.polygon(
                                        [
                                            [from[0] - x, from[1] - y],
                                            [to[0] - x, to[1] - y],
                                            [to[0] + x, to[1] + y],
                                            [from[0] + x, from[1] + y],
                                        ],
                                        [colors[0], colors[1], colors[1], colors[0]],
                                        false,
                                    );
                                }
                            }
                        }
                        "draw_circle_color" | "draw_circle_colour" => {
                            canvas.circle_color(from, num(2), yes(5), [color(3), color(4)]);
                        }
                        "draw_rectangle_color" | "draw_rectangle_colour" => {
                            let [l, t] = [from[0].min(to[0]), from[1].min(to[1])];
                            let [r, b] = [from[0].max(to[0]), from[1].max(to[1])];
                            canvas.rectangle_color(
                                [l, t],
                                [r, b],
                                [color(4), color(5), color(6), color(7)],
                                true,
                            );
                        }
                        _ => {
                            let solid = name == "draw_triangle";
                            let colors = if solid {
                                [base; 3]
                            } else {
                                [color(6), color(7), color(8)]
                            };
                            canvas.polygon(
                                [from, to, [num(4), num(5)]],
                                colors,
                                yes(if solid { 6 } else { 9 }),
                            );
                        }
                    }
                }
                Undefined
            }
            "audio_group_load" => Bool(self.world.audio.load_group(
                &self.world.root,
                &self.world.bundle_root,
                integer(0),
            )?),
            "audio_group_unload" => Bool(self.world.audio.unload_group(integer(0))),
            "audio_group_is_loaded" => Bool(self.world.audio.group_loaded(integer(0))),
            "audio_exists" | "sound_exists" => Bool(self.world.audio.exists(integer(0))),
            "audio_create_stream" => {
                let path = self.world.read_path(&text(0));
                Int(path
                    .map(|path| self.world.audio.create_stream(path))
                    .transpose()?
                    .unwrap_or(-1))
            }
            "audio_destroy_stream" => Bool(self.world.audio.destroy_stream(integer(0))),
            "audio_channel_num" => {
                self.world.audio.channel_count(integer(0));
                Undefined
            }
            "audio_play_sound" | "sound_play" | "sound_loop" => Int(self.world.audio.start(
                &self.world.root,
                &self.world.bundle_root,
                integer(0),
                crate::audio::PlaySound {
                    priority: num(1),
                    looping: yes(2) || name == "sound_loop",
                    gain: args.get(3).map(Value::real),
                    offset: args.get(4).map(Value::real),
                    pitch: args.get(5).map(Value::real),
                    ..Default::default()
                },
            )?),
            "audio_stop_sound" | "sound_stop" => {
                self.world.audio.stop(integer(0));
                Undefined
            }
            "audio_stop_all" | "sound_stop_all" => {
                self.world.audio.clear();
                Undefined
            }
            "audio_is_playing" | "sound_isplaying" => Bool(self.world.audio.is_playing(integer(0))),
            "audio_is_paused" => Bool(self.world.audio.is_paused(integer(0))),
            "audio_pause_sound" | "audio_resume_sound" | "audio_pause_all" | "audio_resume_all" => {
                self.world.audio.pause(
                    (!name.ends_with("_all")).then(|| integer(0)),
                    name.contains("pause"),
                );
                Undefined
            }
            "audio_set_master_gain" => {
                self.world.audio.set_master_gain(num(1));
                Undefined
            }
            "audio_master_gain" | "sound_global_volume" => {
                self.world.audio.set_master_gain(num(0));
                Undefined
            }
            "audio_get_master_gain" => Real(self.world.audio.master_gain()),
            "audio_sound_gain" | "sound_volume" => {
                self.world.audio.gain(integer(0), num(1), num(2));
                Undefined
            }
            "audio_sound_get_gain" => Real(self.world.audio.sound_gain(integer(0))),
            "audio_sound_pitch" => {
                self.world.audio.pitch(integer(0), num(1));
                Undefined
            }
            "audio_sound_get_pitch" => Real(self.world.audio.sound_pitch(integer(0))),
            "audio_sound_length" => Real(self.world.audio.track_length(
                &self.world.root,
                &self.world.bundle_root,
                integer(0),
            )?),
            "audio_sound_get_track_position" => Real(self.world.audio.track_position(integer(0))),
            "audio_sound_set_track_position" => {
                self.world.audio.seek(integer(0), num(1));
                Undefined
            }
            "font_add_sprite_ext" => {
                Int(self
                    .world
                    .assets
                    .graphics
                    .sprite_font(integer(0), &text(1), yes(2), num(3))?)
            }
            "font_add_sprite" => {
                let first = integer(1).max(0) as u32;
                let sprite = self
                    .world
                    .assets
                    .graphics
                    .sprite(integer(0))
                    .ok_or_else(|| Error::new("invalid font sprite"))?;
                let mapping: String = (first..first.saturating_add(sprite.frames.len() as u32))
                    .map(|codepoint| char::from_u32(codepoint).unwrap_or('\u{fffd}'))
                    .collect();
                Int(self
                    .world
                    .assets
                    .graphics
                    .sprite_font(integer(0), &mapping, yes(2), num(3))?)
            }
            "font_delete" => {
                if let Some(font) = self
                    .world
                    .assets
                    .graphics
                    .fonts
                    .get_mut(integer(0) as usize)
                {
                    *font = None;
                }
                Undefined
            }
            "font_exists" => Bool(
                self.world
                    .assets
                    .graphics
                    .fonts
                    .get(integer(0) as usize)
                    .is_some_and(Option::is_some),
            ),
            "draw_set_font" => {
                self.world.text_style.font = integer(0);
                Undefined
            }
            "draw_get_font" => Int(self.world.text_style.font),
            "draw_set_halign" => {
                self.world.text_style.horizontal = integer(0);
                Undefined
            }
            "draw_get_halign" => Int(self.world.text_style.horizontal),
            "draw_set_valign" => {
                self.world.text_style.vertical = integer(0);
                Undefined
            }
            "draw_get_valign" => Int(self.world.text_style.vertical),
            "draw_text_transformed"
            | "draw_text_ext_transformed"
            | "draw_text_color"
            | "draw_text_colour"
            | "draw_text_transformed_color"
            | "draw_text_transformed_colour"
            | "draw_text_ext_color"
            | "draw_text_ext_colour"
            | "draw_text_ext_transformed_color"
            | "draw_text_ext_transformed_colour" => {
                let mut text = text(2);
                if self.program.info.version[0] < 2 {
                    text = text.replace('#', "\n");
                }
                let (layout, mut i) = if name.contains("_ext") {
                    ([num(3), num(4)], 5)
                } else {
                    ([-1.0, -1.0], 3)
                };
                let mut draw = default_sprite_draw([num(0), num(1)]);
                if name.contains("transformed") {
                    draw.scale = [num(i), num(i + 1)];
                    draw.angle = num(i + 2);
                    i += 3;
                }
                if name.ends_with("color") || name.ends_with("colour") {
                    draw.gradient = Some(Gradient {
                        colors: std::array::from_fn(|c| Color(integer(i + c) as u32)),
                        rect: [0.0; 4],
                    });
                    draw.alpha = num(i + 4);
                }
                self.world.paint_text_at(&text, layout, draw)?;
                Undefined
            }
            "draw_text" | "draw_text_ext" | "string_width" | "string_height"
            | "string_width_ext" | "string_height_ext" => {
                let draw = name.starts_with("draw_");
                let index = if draw { 2 } else { 0 };
                let mut text = text(index);
                if self.program.info.version[0] < 2 {
                    text = text.replace('#', "\n");
                }
                let layout = if name.ends_with("_ext") {
                    [num(index + 1), num(index + 2)]
                } else {
                    [-1.0, -1.0]
                };
                if draw {
                    self.world.paint_text(&text, [num(0), num(1)], layout)?;
                    Undefined
                } else {
                    let size = self.world.assets.graphics.text_size(
                        &text,
                        self.world.text_style.font,
                        layout[0],
                        layout[1],
                    );
                    Real(size[usize::from(name.contains("height"))])
                }
            }
            "draw_self" => {
                if let Some(id) = id {
                    self.world.paint_instance(id)?;
                }
                Undefined
            }
            "draw_sprite_part" | "draw_sprite_part_ext" | "draw_sprite_general" => {
                let mut draw = default_sprite_draw([num(6), num(7)]);
                draw.id = integer(0);
                draw.frame = if num(1) < 0.0 {
                    id.and_then(|id| self.world.instances.get(&id))
                        .map(|inst| inst.image_index)
                        .unwrap_or(0.0)
                } else {
                    num(1)
                };
                let rect = [num(2), num(3), num(4), num(5)];
                match name {
                    "draw_sprite_general" => {
                        draw.scale = [num(8), num(9)];
                        draw.angle = num(10);
                        draw.gradient = Some(Gradient {
                            colors: std::array::from_fn(|i| Color(integer(11 + i) as u32)),
                            rect: [0.0, 0.0, rect[2], rect[3]],
                        });
                        draw.alpha = num(15);
                    }
                    "draw_sprite_part_ext" => {
                        draw.scale = [num(8), num(9)];
                        draw.blend = Color(integer(10) as u32);
                        draw.alpha = num(11);
                    }
                    _ => draw.alpha = self.world.alpha,
                }
                self.world.paint_part(rect, draw)?;
                Undefined
            }
            "draw_sprite"
            | "draw_sprite_ext"
            | "draw_sprite_stretched"
            | "draw_sprite_stretched_ext" => {
                let mut draw = default_sprite_draw([num(2), num(3)]);
                draw.id = integer(0);
                draw.frame = if num(1) < 0.0 {
                    id.and_then(|id| self.world.instances.get(&id))
                        .map(|inst| inst.image_index)
                        .unwrap_or(0.0)
                } else {
                    num(1)
                };
                draw.alpha = self.world.alpha;
                if name.starts_with("draw_sprite_stretched") {
                    if name.ends_with("_ext") {
                        draw.blend = Color(integer(6) as u32);
                        draw.alpha = num(7);
                    }
                    self.world.paint_stretched(draw, [num(4), num(5)])?;
                } else {
                    if name == "draw_sprite_ext" {
                        draw.scale = [num(4), num(5)];
                        draw.angle = num(6);
                        draw.blend = Color(integer(7) as u32);
                        draw.alpha = num(8);
                    }
                    self.world.paint_sprite(draw)?;
                }
                Undefined
            }
            "draw_sprite_tiled"
            | "draw_sprite_tiled_ext"
            | "draw_background_tiled"
            | "draw_background_tiled_ext" => {
                let background = name.starts_with("draw_background");
                let x = if background { 1 } else { 2 };
                let mut draw = default_sprite_draw([num(x), num(x + 1)]);
                draw.id = integer(0);
                if !background {
                    draw.frame = if num(1) < 0.0 {
                        id.and_then(|id| self.world.instances.get(&id))
                            .map(|inst| inst.image_index)
                            .unwrap_or(0.0)
                    } else {
                        num(1)
                    };
                }
                if name.ends_with("_ext") {
                    draw.scale = [num(x + 2), num(x + 3)];
                    draw.blend = Color(integer(x + 4) as u32);
                    draw.alpha = num(x + 5);
                } else {
                    draw.alpha = self.world.alpha;
                }
                self.world.paint_tiled(draw, background)?;
                Undefined
            }
            "merge_color" | "merge_colour" => {
                let (a, b) = (integer(0), integer(1));
                let amount = num(2).clamp(0.0, 1.0);
                let color = [0, 8, 16]
                    .into_iter()
                    .map(|shift| {
                        let from = f64::from((a >> shift) & 255);
                        let to = f64::from((b >> shift) & 255);
                        ((from + (to - from) * amount).round() as i32) << shift
                    })
                    .fold(0, |a, b| a | b);
                Int(color)
            }
            "make_color_rgb" | "make_colour_rgb" => Int(integer(0).clamp(0, 255)
                | integer(1).clamp(0, 255) << 8
                | integer(2).clamp(0, 255) << 16),
            "color_get_red" | "colour_get_red" => Int(integer(0) & 255),
            "color_get_green" | "colour_get_green" => Int((integer(0) >> 8) & 255),
            "color_get_blue" | "colour_get_blue" => Int((integer(0) >> 16) & 255),
            "display_set_gui_size" => {
                self.world.gui_size = Some([integer(0), integer(1)]);
                self.world.gui_transform = [1.0, 1.0, 0.0, 0.0];
                Undefined
            }
            "display_set_gui_maximise" | "display_set_gui_maximize" => {
                let scale = |i| {
                    args.get(i)
                        .map(Value::real)
                        .filter(|n| n.is_finite() && *n > 0.0)
                        .unwrap_or(1.0)
                };
                self.world.gui_size = Some([-1, -1]);
                self.world.gui_transform = [scale(0), scale(1), num(2), num(3)];
                Undefined
            }
            "display_get_gui_width" | "display_get_gui_height" => {
                let size = self.world.gui_dimensions(self.window_size());
                Real(size[usize::from(name.ends_with("height"))])
            }
            "camera_create" | "camera_create_view" => {
                let camera = if name == "camera_create_view" {
                    Camera {
                        x: num(0),
                        y: num(1),
                        width: num(2),
                        height: num(3),
                        angle: num(4),
                        target: args.get(5).map(Value::id).unwrap_or(-1),
                        speed: [6, 7].map(|i| args.get(i).map(Value::real).unwrap_or(-1.0)),
                        border: [8, 9].map(|i| args.get(i).map(Value::real).unwrap_or(32.0)),
                        ..Camera::default()
                    }
                } else {
                    Camera::default()
                };
                Int(self.world.render.create_camera(camera)?)
            }
            "camera_destroy" => {
                self.world.render.cameras.remove(&integer(0));
                Undefined
            }
            "camera_get_view_x"
            | "camera_get_view_y"
            | "camera_get_view_width"
            | "camera_get_view_height"
            | "camera_get_view_angle"
            | "camera_get_view_border_x"
            | "camera_get_view_border_y"
            | "camera_get_view_speed_x"
            | "camera_get_view_speed_y"
            | "camera_get_view_target" => {
                let camera = self.world.render.camera(integer(0))?;
                match name {
                    "camera_get_view_x" => Real(camera.x),
                    "camera_get_view_y" => Real(camera.y),
                    "camera_get_view_width" => Real(camera.width),
                    "camera_get_view_height" => Real(camera.height),
                    "camera_get_view_angle" => Real(camera.angle),
                    "camera_get_view_border_x" => Real(camera.border[0]),
                    "camera_get_view_border_y" => Real(camera.border[1]),
                    "camera_get_view_speed_x" => Real(camera.speed[0]),
                    "camera_get_view_speed_y" => Real(camera.speed[1]),
                    _ => Int(camera.target),
                }
            }
            "camera_set_view_pos"
            | "camera_set_view_size"
            | "camera_set_view_angle"
            | "camera_set_view_border"
            | "camera_set_view_speed"
            | "camera_set_view_target" => {
                let cam_id = integer(0);
                let camera = self.world.render.camera_mut(cam_id)?;
                match name {
                    "camera_set_view_pos" => {
                        camera.x = num(1);
                        camera.y = num(2);
                        self.world.sync_camera_to_views(cam_id);
                    }
                    "camera_set_view_size" => {
                        camera.width = num(1);
                        camera.height = num(2);
                        self.world.sync_camera_to_views(cam_id);
                    }
                    "camera_set_view_angle" => camera.angle = num(1),
                    "camera_set_view_border" => camera.border = [num(1), num(2)],
                    "camera_set_view_speed" => camera.speed = [num(1), num(2)],
                    _ => camera.target = integer(1),
                }
                Undefined
            }
            "camera_set_view_mat" | "camera_set_proj_mat" => {
                let camera = self.world.render.camera_mut(integer(0))?;
                let matrix = array_matrix(&get(1))?;
                if name == "camera_set_view_mat" {
                    camera.view_matrix = Some(matrix);
                } else {
                    camera.projection_matrix = Some(matrix);
                }
                Undefined
            }
            "camera_get_view_mat" | "camera_get_proj_mat" => {
                let camera = self.world.render.camera(integer(0))?;
                let matrix = if name == "camera_get_view_mat" {
                    camera.view_matrix
                } else {
                    camera.projection_matrix
                };
                Value::array(matrix.unwrap_or(IDENTITY).into_iter().map(Real).collect())
            }
            "matrix_build_identity" => Value::array(IDENTITY.into_iter().map(Real).collect()),
            "matrix_multiply" => {
                let left = array_matrix(&get(0))?;
                let right = array_matrix(&get(1))?;
                Value::array(
                    (0..16)
                        .map(|i| {
                            Real(
                                (0..4)
                                    .map(|j| left[(i / 4) * 4 + j] * right[j * 4 + i % 4])
                                    .sum(),
                            )
                        })
                        .collect(),
                )
            }
            "view_get_camera" => Int(self.world.view_camera(integer(0) as usize)),
            "view_set_camera" => {
                self.world
                    .set_view_camera(integer(0) as usize, integer(1))?;
                Undefined
            }
            "vertex_create_buffer" | "vertex_create_buffer_ext" => {
                Int(self.world.render.vertex_create()?)
            }
            "vertex_delete_buffer" => {
                self.world.render.buffers.remove(&integer(0));
                Undefined
            }
            "vertex_format_begin" => {
                self.world.render.current_format = Some(Vec::new());
                Undefined
            }
            "vertex_format_add_position"
            | "vertex_format_add_position_3d"
            | "vertex_format_add_normal"
            | "vertex_format_add_colour"
            | "vertex_format_add_color"
            | "vertex_format_add_textcoord"
            | "vertex_format_add_texcoord"
            | "vertex_format_add_custom" => {
                let entry = match name {
                    "vertex_format_add_position" => (1, 1),
                    "vertex_format_add_position_3d" => (2, 1),
                    "vertex_format_add_normal" => (2, 3),
                    "vertex_format_add_textcoord" | "vertex_format_add_texcoord" => (1, 5),
                    "vertex_format_add_custom" => (integer(0), integer(1)),
                    _ => (4, 2),
                };
                self.world
                    .render
                    .current_format
                    .as_mut()
                    .ok_or_else(|| Error::new("vertex format was not started"))?
                    .push(entry);
                Undefined
            }
            "vertex_format_end" => Int(self.world.render.vertex_format_finish()?),
            "vertex_format_delete" => {
                self.world.render.vertex_formats.remove(&integer(0));
                Undefined
            }
            "surface_create" => Int(self.world.render.create_surface(integer(0), integer(1))?),
            "surface_exists" => Bool(
                (integer(0) == 0 && self.world.render.application_surface_enabled)
                    || self.world.render.surface(integer(0)).is_some(),
            ),
            "surface_free" => {
                self.world.render.free_surface(integer(0));
                Undefined
            }
            "surface_resize" => {
                let (w, h) = (integer(1), integer(2));
                if integer(0) == 0 {
                    self.world.render.application_size = Some((w.max(1) as u32, h.max(1) as u32));
                } else if self.world.render.surface(integer(0)).is_some() {
                    self.world.render.resize_surface(integer(0), w, h)?;
                }
                Undefined
            }
            "surface_set_target" => Bool(self.world.render.set_target(integer(0))),
            "surface_reset_target" => Bool(self.world.render.reset_target()),
            "surface_get_target" => Int(self.world.render.target_id()),
            "surface_get_width" | "surface_get_height" => {
                let size = if integer(0) == 0 {
                    self.world
                        .canvas
                        .as_ref()
                        .map(|canvas| canvas.dimensions())
                        .or(self.world.render.application_size)
                        .unwrap_or(self.window_size())
                } else {
                    self.world
                        .render
                        .surface(integer(0))
                        .map(|canvas| canvas.dimensions())
                        .unwrap_or((0, 0))
                };
                Int(if name.ends_with("width") {
                    size.0 as i32
                } else {
                    size.1 as i32
                })
            }
            "surface_getpixel" | "surface_getpixel_ext" => {
                let [r, g, b, a] = self
                    .world
                    .surface(integer(0))
                    .map(|surface| surface.pixel(integer(1), integer(2)))
                    .unwrap_or_default();
                Int(i32::from_le_bytes([
                    r,
                    g,
                    b,
                    if name.ends_with("_ext") { a } else { 0 },
                ]))
            }
            "draw_surface"
            | "draw_surface_ext"
            | "draw_surface_stretched"
            | "draw_surface_stretched_ext"
            | "draw_surface_part"
            | "draw_surface_part_ext" => {
                let id = integer(0);
                let mut style = default_sprite_draw([num(1), num(2)]);
                style.alpha = self.world.alpha;
                let mut part = None;
                match name {
                    "draw_surface_ext" => {
                        style.scale = [num(3), num(4)];
                        style.angle = num(5);
                        style.blend = Color(integer(6) as u32);
                        style.alpha = num(7);
                    }
                    "draw_surface_stretched" | "draw_surface_stretched_ext" => {
                        if let Some(surface) = self.world.surface(id) {
                            let (w, h) = surface.dimensions();
                            style.scale = [num(3) / f64::from(w), num(4) / f64::from(h)];
                        }
                        if name.ends_with("_ext") {
                            style.blend = Color(integer(5) as u32);
                            style.alpha = num(6);
                        }
                    }
                    "draw_surface_part" | "draw_surface_part_ext" => {
                        part = Some([num(1), num(2), num(3), num(4)]);
                        style.position = [num(5), num(6)];
                        if name.ends_with("_ext") {
                            style.scale = [num(7), num(8)];
                            style.blend = Color(integer(9) as u32);
                            style.alpha = num(10);
                        }
                    }
                    _ => {}
                }
                self.world.surface_draw(id, style, part)?;
                Undefined
            }
            "layer_force_draw_depth" => {
                self.world.render.forced_depth = yes(0).then(|| integer(1));
                Undefined
            }
            "layer_is_draw_depth_forced" => Bool(self.world.render.forced_depth.is_some()),
            "layer_get_forced_depth" => Int(self.world.render.forced_depth.unwrap_or(0)),
            "layer_create" => {
                let id = self
                    .world
                    .layers
                    .iter()
                    .map(|layer| layer.id)
                    .max()
                    .unwrap_or(0)
                    .max(0)
                    .checked_add(1)
                    .ok_or_else(|| Error::new("layer id limit exceeded"))?;
                let title = args
                    .get(1)
                    .map(Value::to_string)
                    .unwrap_or_else(|| format!("layer{id}"));
                self.world
                    .layers
                    .push(Layer::empty(id, Arc::from(title), integer(0)));
                Int(id)
            }
            "layer_get_all" => Value::array(
                self.world
                    .layers
                    .iter()
                    .map(|layer| Int(layer.id))
                    .collect(),
            ),
            "layer_get_id_at_depth" => {
                let target_depth = integer(0);
                let mut ids: Vec<Value> = self
                    .world
                    .layers
                    .iter()
                    .filter(|layer| layer.depth == target_depth)
                    .map(|layer| Int(layer.id))
                    .collect();
                if ids.is_empty() {
                    ids.push(Int(-1));
                }
                Value::array(ids)
            }
            "layer_get_id"
            | "layer_exists"
            | "layer_get_name"
            | "layer_get_depth"
            | "layer_depth"
            | "layer_get_visible"
            | "layer_set_visible"
            | "layer_get_x"
            | "layer_get_y"
            | "layer_x"
            | "layer_y"
            | "layer_get_hspeed"
            | "layer_get_vspeed"
            | "layer_hspeed"
            | "layer_vspeed"
            | "layer_tilemap_get_id"
            | "layer_background_get_id"
            | "layer_background_visible"
            | "layer_background_get_visible"
            | "layer_get_all_elements" => {
                let selector = get(0);
                let layer = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => {
                        let target = other.id();
                        target == layer.id
                            || matches!(&layer.data, LayerData::Background(bg) if bg.element_id == target)
                            || matches!(&layer.data, LayerData::TileMap(map) if map.element_id == target)
                    }
                });
                let Some(layer) = layer else {
                    return Ok(match name {
                        "layer_exists" => Bool(false),
                        name if name.ends_with("_id") => Int(-1),
                        "layer_get_all_elements" => Value::array(Vec::new()),
                        _ => Undefined,
                    });
                };
                match name {
                    "layer_get_id" => Int(layer.id),
                    "layer_exists" => Bool(true),
                    "layer_get_name" => Text(layer.name.clone()),
                    "layer_get_depth" => Int(layer.depth),
                    "layer_depth" => {
                        let new_depth = integer(1);
                        let layer_id = layer.id;
                        layer.depth = new_depth;
                        for instance in self.world.instances.values_mut() {
                            if instance.layer == layer_id {
                                instance.depth = f64::from(new_depth);
                            }
                        }
                        Undefined
                    }
                    "layer_get_visible" => Bool(layer.visible),
                    "layer_set_visible" => {
                        layer.visible = yes(1);
                        Undefined
                    }
                    "layer_get_x" => Real(layer.position[0]),
                    "layer_get_y" => Real(layer.position[1]),
                    "layer_x" => {
                        layer.position[0] = num(1);
                        Undefined
                    }
                    "layer_y" => {
                        layer.position[1] = num(1);
                        Undefined
                    }
                    "layer_get_hspeed" => Real(layer.speed[0]),
                    "layer_get_vspeed" => Real(layer.speed[1]),
                    "layer_hspeed" => {
                        layer.speed[0] = num(1);
                        Undefined
                    }
                    "layer_vspeed" => {
                        layer.speed[1] = num(1);
                        Undefined
                    }
                    "layer_get_all_elements" => {
                        let mut elems: Vec<Value> = match &layer.data {
                            LayerData::Instances(instances) => {
                                instances.iter().copied().map(Int).collect()
                            }
                            LayerData::TileMap(map) => vec![Int(map.element_id)],
                            LayerData::Background(bg) => vec![Int(bg.element_id)],
                            LayerData::Assets { tiles, sprites } => sprites
                                .iter()
                                .map(|s| Int(s.element_id))
                                .chain(tiles.iter().map(|t| Int(t.element_id)))
                                .collect(),
                            LayerData::Empty => Vec::new(),
                        };
                        elems.extend(layer.extra_sprites.iter().map(|s| Int(s.element_id)));
                        elems.extend(layer.extra_tiles.iter().map(|t| Int(t.element_id)));
                        Value::array(elems)
                    }
                    "layer_tilemap_get_id" => Int(match &layer.data {
                        LayerData::TileMap(map) => map.element_id,
                        _ => -1,
                    }),
                    "layer_background_get_id" => Int(match &layer.data {
                        LayerData::Background(bg) => bg.element_id,
                        _ => -1,
                    }),
                    "layer_background_get_visible" => {
                        Bool(matches!(&layer.data, LayerData::Background(bg) if bg.visible))
                    }
                    _ => {
                        if let LayerData::Background(bg) = &mut layer.data {
                            bg.visible = yes(1);
                        }
                        Undefined
                    }
                }
            }
            "tilemap_get"
            | "tilemap_set"
            | "tilemap_get_width"
            | "tilemap_get_height"
            | "tilemap_get_tileset" => {
                let target = integer(0);
                let layer = self.world.layers.iter_mut().find(|layer| {
                    layer.id == target
                        || matches!(&layer.data, LayerData::TileMap(map) if map.element_id == target)
                });
                let Some(LayerData::TileMap(map)) = layer.map(|layer| &mut layer.data) else {
                    return Ok(Int(-1));
                };
                match name {
                    "tilemap_get_width" => Int(map.width as i32),
                    "tilemap_get_height" => Int(map.height as i32),
                    "tilemap_get_tileset" => Int(map.tileset),
                    "tilemap_get" => Int(map
                        .index(integer(1), integer(2))
                        .map(|offset| map.cells[offset] as i32)
                        .unwrap_or(-1)),
                    _ => {
                        if let Some(offset) = map.index(integer(2), integer(3)) {
                            map.cells[offset] = integer(1) as u32;
                            Bool(true)
                        } else {
                            Bool(false)
                        }
                    }
                }
            }
            "application_surface_draw_enable" => {
                self.world.render.application_surface_draw = yes(0);
                Undefined
            }
            "application_surface_enable" => {
                self.world.render.application_surface_enabled = yes(0);
                Undefined
            }
            "shaders_are_supported" => Bool(true),
            "shader_is_compiled" => {
                let shader_id = integer(0);
                let supported = shader_id >= 0
                    && (self
                        .world
                        .assets
                        .shader_names
                        .get(shader_id as usize)
                        .is_some_and(|name| crate::shaders::is_shader_supported(name))
                        || self.world.can_compile_gpu_shader(shader_id));
                Bool(supported)
            }
            "texturegroup_get_textures" => Value::array(
                self.world
                    .assets
                    .graphics
                    .texture_groups
                    .get(text(0).as_str())
                    .into_iter()
                    .flatten()
                    .copied()
                    .map(Int)
                    .collect(),
            ),
            "texturegroup_get_names" => Value::array(
                self.world
                    .assets
                    .graphics
                    .texture_groups
                    .keys()
                    .cloned()
                    .map(Text)
                    .collect(),
            ),
            "texture_prefetch" => Bool(self.world.assets.graphics.prefetch_texture(integer(0))?),
            "texture_is_ready" => Bool(self.world.assets.graphics.texture_ready(integer(0))),
            "texture_flush" => {
                self.world.assets.graphics.flush_texture(integer(0));
                Undefined
            }
            "shader_current" => Int(self.world.render.current_shader),
            "shader_get_uniform" | "shader_get_sampler_index" => Int(self
                .world
                .render
                .get_or_create_uniform(integer(0), &text(1))),
            "shader_reset" => {
                self.world.render.current_shader = -1;
                Undefined
            }
            "gpu_set_texfilter" | "texture_set_interpolation" => {
                self.world.render.raster.linear = yes(0);
                Undefined
            }
            "gpu_get_texfilter" => Bool(self.world.render.raster.linear),
            "gpu_set_blendenable" => {
                self.world.render.raster.blend = yes(0);
                Undefined
            }
            "gpu_get_blendenable" => Bool(self.world.render.raster.blend),
            "gpu_set_blendmode" | "draw_set_blend_mode" => {
                self.world.render.raster.set_blend_mode(integer(0));
                Undefined
            }
            "gpu_get_blendmode" => Int(self.world.render.raster.blend_mode()),
            "gpu_set_blendmode_ext"
            | "gpu_set_blendmode_ext_sepalpha"
            | "draw_set_blend_mode_ext" => {
                let factors = raster_arguments::<4>(&args).map(|v| v.id().clamp(1, 11) as u8);
                self.world.render.raster.factors = if name.ends_with("sepalpha") {
                    factors
                } else {
                    [factors[0], factors[1], factors[0], factors[1]]
                };
                Undefined
            }
            "gpu_get_blendmode_ext" | "gpu_get_blendmode_ext_sepalpha" => {
                let count = if name.ends_with("sepalpha") { 4 } else { 2 };
                Value::array(
                    self.world
                        .render
                        .raster
                        .factors
                        .into_iter()
                        .take(count)
                        .map(|v| Int(i32::from(v)))
                        .collect(),
                )
            }
            "gpu_set_blendequation" | "gpu_set_blendequation_sepalpha" => {
                let values = raster_arguments::<2>(&args).map(|v| v.id().clamp(1, 5) as u8);
                let first = values[0];
                let second = if name.ends_with("sepalpha") {
                    values[1]
                } else {
                    first
                };
                self.world.render.raster.equations = [first, second];
                Undefined
            }
            "gpu_get_blendequation" => Int(i32::from(self.world.render.raster.equations[0])),
            "gpu_get_blendequation_sepalpha" => Value::array(
                self.world
                    .render
                    .raster
                    .equations
                    .into_iter()
                    .map(|v| Int(i32::from(v)))
                    .collect(),
            ),
            "gpu_set_colorwriteenable" | "gpu_set_colourwriteenable" => {
                self.world.render.raster.color_mask =
                    raster_arguments::<4>(&args).map(|v| v.truth());
                Undefined
            }
            "gpu_get_colorwriteenable" | "gpu_get_colourwriteenable" => Value::array(
                self.world
                    .render
                    .raster
                    .color_mask
                    .into_iter()
                    .map(Bool)
                    .collect(),
            ),
            "gpu_set_alphatestenable" => {
                self.world.render.raster.alpha_test = yes(0);
                Undefined
            }
            "gpu_get_alphatestenable" => Bool(self.world.render.raster.alpha_test),
            "gpu_set_alphatestref" => {
                self.world.render.raster.alpha_ref = integer(0).clamp(0, 255) as u8;
                Undefined
            }
            "gpu_get_alphatestref" => Int(i32::from(self.world.render.raster.alpha_ref)),
            "gpu_set_fog" | "d3d_set_fog" => {
                let [enabled, color, start, end] = raster_arguments::<4>(&args);
                self.world.render.fog = Some(Fog {
                    enabled: enabled.truth(),
                    color: Color(color.id() as u32),
                    start: start.real(),
                    end: end.real(),
                });
                Undefined
            }
            "gpu_get_fog" => {
                let values = self
                    .world
                    .render
                    .fog
                    .map(|fog| {
                        vec![
                            Bool(fog.enabled),
                            Int(fog.color.0 as i32),
                            Real(fog.start),
                            Real(fog.end),
                        ]
                    })
                    .unwrap_or_else(|| vec![Bool(false), Int(0), Real(0.0), Real(0.0)]);
                Value::array(values)
            }
            "window_set_size" => {
                self.world.render.window_size = Some((
                    integer(0).clamp(1, 8192) as u32,
                    integer(1).clamp(1, 8192) as u32,
                ));
                Undefined
            }
            "window_set_caption" => {
                self.world.render.window_caption = Some(text(0));
                Undefined
            }
            "window_get_caption" => Text(Arc::from(self.window_caption())),
            "window_set_fullscreen" => {
                self.world.render.fullscreen = yes(0);
                Undefined
            }
            "window_get_fullscreen" => Bool(self.fullscreen()),
            "window_enable_borderless_fullscreen" => {
                self.world.render.borderless_fullscreen = yes(0);
                Undefined
            }
            "display_get_width" => Int(self.display_size().0 as i32),
            "display_get_height" => Int(self.display_size().1 as i32),
            "window_get_width" => Int(self.window_size().0 as i32),
            "window_get_height" => Int(self.window_size().1 as i32),
            // === Layer & Layer Element Built-ins ===
            "layer_get_element_type" => {
                let elem = integer(0);
                let mut kind = 0; // layerelementtype_undefined
                for layer in &self.world.layers {
                    if layer.find_sprite(elem).is_some() {
                        kind = 4; // layerelementtype_sprite
                        break;
                    }
                    if layer.find_tile(elem).is_some() {
                        kind = 7; // layerelementtype_tile
                        break;
                    }
                    match &layer.data {
                        LayerData::Background(bg) if bg.element_id == elem || layer.id == elem => {
                            kind = 1; // layerelementtype_background
                            break;
                        }
                        LayerData::Instances(instances) if instances.contains(&elem) => {
                            kind = 2; // layerelementtype_instance
                            break;
                        }
                        LayerData::TileMap(map) if map.element_id == elem || layer.id == elem => {
                            kind = 5; // layerelementtype_tilemap
                            break;
                        }
                        _ => {}
                    }
                }
                if kind == 0 && self.world.instances.contains_key(&elem) {
                    kind = 2;
                }
                Int(kind)
            }
            "layer_get_element_layer" => {
                let elem = integer(0);
                let found = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| {
                        layer.find_sprite(elem).is_some()
                            || layer.find_tile(elem).is_some()
                            || match &layer.data {
                                LayerData::Background(bg) => {
                                    bg.element_id == elem || layer.id == elem
                                }
                                LayerData::Instances(instances) => instances.contains(&elem),
                                LayerData::TileMap(map) => {
                                    map.element_id == elem || layer.id == elem
                                }
                                LayerData::Assets { .. } | LayerData::Empty => false,
                            }
                    })
                    .map(|layer| layer.id)
                    .unwrap_or(-1);
                Int(found)
            }
            "layer_instance_get_instance" => {
                let elem = integer(0);
                if self.world.instances.contains_key(&elem) {
                    Int(elem)
                } else {
                    Int(-4)
                }
            }
            "layer_destroy" => {
                let selector = get(0);
                let mut doomed_layers: Vec<i32> = Vec::new();
                let mut target_ids: Vec<i32> = Vec::new();
                for layer in &self.world.layers {
                    let matches = match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    };
                    if matches {
                        doomed_layers.push(layer.id);
                        if let LayerData::Instances(instances) = &layer.data {
                            for &inst_id in instances {
                                if !target_ids.contains(&inst_id) {
                                    target_ids.push(inst_id);
                                }
                            }
                        }
                    }
                }
                if !doomed_layers.is_empty() {
                    for &inst_id in &self.world.order {
                        if let Some(inst) = self.world.instances.get(&inst_id) {
                            if doomed_layers.contains(&inst.layer)
                                && !target_ids.contains(&inst_id)
                            {
                                target_ids.push(inst_id);
                            }
                        }
                    }
                    for inst_id in target_ids {
                        self.destroy_instance(inst_id, true, depth)?;
                    }
                    self.world
                        .layers
                        .retain(|layer| !doomed_layers.contains(&layer.id));
                }
                Undefined
            }
            "layer_destroy_instances" => {
                let selector = get(0);
                let mut target_layer_id = None;
                let mut target_ids: Vec<i32> = Vec::new();
                for layer in &mut self.world.layers {
                    let matches = match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    };
                    if matches {
                        target_layer_id = Some(layer.id);
                        if let LayerData::Instances(instances) = &mut layer.data {
                            target_ids.extend(instances.drain(..));
                        }
                        break;
                    }
                }
                if let Some(layer_id) = target_layer_id {
                    for &inst_id in &self.world.order {
                        if let Some(inst) = self.world.instances.get(&inst_id) {
                            if inst.layer == layer_id && !target_ids.contains(&inst_id) {
                                target_ids.push(inst_id);
                            }
                        }
                    }
                }
                for inst_id in target_ids {
                    self.destroy_instance(inst_id, true, depth)?;
                }
                Undefined
            }
            "layer_add_instance" => {
                let selector = get(0);
                let inst_id = integer(1);
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    let layer_id = layer.id;
                    let layer_depth = layer.depth;
                    match &mut layer.data {
                        LayerData::Instances(instances) => {
                            if !instances.contains(&inst_id) {
                                instances.push(inst_id);
                            }
                        }
                        LayerData::Empty => {
                            layer.data = LayerData::Instances(vec![inst_id]);
                        }
                        _ => {}
                    }
                    let changed = self
                        .world
                        .instances
                        .get(&inst_id)
                        .is_some_and(|inst| inst.layer != layer_id);
                    let new_order = changed.then(|| self.world.alloc_depth_order());
                    if let Some(inst) = self.world.instances.get_mut(&inst_id) {
                        inst.layer = layer_id;
                        inst.depth = f64::from(layer_depth);
                        if let Some(order) = new_order {
                            inst.depth_order = order;
                        }
                    }
                }
                Undefined
            }
            "layer_has_instance" => {
                let selector = get(0);
                let inst_id = integer(1);
                let has = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| {
                        matches!(&layer.data, LayerData::Instances(instances) if instances.contains(&inst_id))
                    });
                Bool(has)
            }
            "layer_element_move" => {
                let elem = integer(0);
                let dst_selector = get(1);
                if let Some(dst_idx) = self.world.layers.iter().position(|layer| match &dst_selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    let dst_layer_id = self.world.layers[dst_idx].id;
                    let dst_layer_depth = self.world.layers[dst_idx].depth;
                    if let Some(src_idx) = self
                        .world
                        .layers
                        .iter()
                        .position(|l| l.find_sprite(elem).is_some())
                    {
                        if src_idx != dst_idx {
                            if let Some(sprite) = self.world.layers[src_idx].remove_sprite(elem) {
                                self.world.layers[dst_idx].push_sprite(sprite);
                            }
                        }
                    } else if let Some(src_idx) = self
                        .world
                        .layers
                        .iter()
                        .position(|l| l.find_tile(elem).is_some())
                    {
                        if src_idx != dst_idx {
                            if let Some(tile) = self.world.layers[src_idx].remove_tile(elem) {
                                self.world.layers[dst_idx].push_tile(tile);
                            }
                        }
                    } else if self.world.instances.contains_key(&elem) {
                        for layer in &mut self.world.layers {
                            if let LayerData::Instances(instances) = &mut layer.data {
                                instances.retain(|&id| id != elem);
                            }
                        }
                        match &mut self.world.layers[dst_idx].data {
                            LayerData::Instances(instances) => {
                                if !instances.contains(&elem) {
                                    instances.push(elem);
                                }
                            }
                            LayerData::Empty => {
                                self.world.layers[dst_idx].data = LayerData::Instances(vec![elem]);
                            }
                            _ => {}
                        }
                        let changed = self
                            .world
                            .instances
                            .get(&elem)
                            .is_some_and(|inst| inst.layer != dst_layer_id);
                        let new_order = changed.then(|| self.world.alloc_depth_order());
                        if let Some(inst) = self.world.instances.get_mut(&elem) {
                            inst.layer = dst_layer_id;
                            inst.depth = f64::from(dst_layer_depth);
                            if let Some(order) = new_order {
                                inst.depth_order = order;
                            }
                        }
                    } else if let Some(src_idx) = self.world.layers.iter().position(|l| {
                        matches!(&l.data, LayerData::Background(bg) if bg.element_id == elem)
                    }) {
                        if src_idx != dst_idx {
                            let moved = std::mem::replace(
                                &mut self.world.layers[src_idx].data,
                                LayerData::Empty,
                            );
                            if matches!(
                                self.world.layers[dst_idx].data,
                                LayerData::Empty | LayerData::Background(_)
                            ) {
                                self.world.layers[dst_idx].data = moved;
                            } else {
                                self.world.layers[src_idx].data = moved;
                            }
                        }
                    } else if let Some(src_idx) = self.world.layers.iter().position(|l| {
                        matches!(&l.data, LayerData::TileMap(map) if map.element_id == elem)
                    }) {
                        if src_idx != dst_idx {
                            let moved = std::mem::replace(
                                &mut self.world.layers[src_idx].data,
                                LayerData::Empty,
                            );
                            if matches!(
                                self.world.layers[dst_idx].data,
                                LayerData::Empty | LayerData::TileMap(_)
                            ) {
                                self.world.layers[dst_idx].data = moved;
                            } else {
                                self.world.layers[src_idx].data = moved;
                            }
                        }
                    }
                }
                Undefined
            }
            "layer_set_target_room" => {
                self.world.target_room = integer(0);
                Undefined
            }
            "layer_get_target_room" => Int(if self.world.target_room >= 0 {
                self.world.target_room
            } else {
                self.world.room
            }),
            "layer_reset_target_room" => {
                self.world.target_room = -1;
                Undefined
            }
            "layer_shader" => {
                let selector = get(0);
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    layer.shader = integer(1);
                }
                Undefined
            }
            "layer_get_shader" => {
                let selector = get(0);
                Int(self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .map(|layer| layer.shader)
                    .unwrap_or(-1))
            }
            "layer_script_begin" | "layer_script_end" => {
                let selector = get(0);
                let script_val = get(1);
                let script = if matches!(script_val, Undefined)
                    || (script_val.is_number() && script_val.id() < 0)
                {
                    None
                } else {
                    Some(script_val)
                };
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    if name == "layer_script_begin" {
                        layer.begin_script = script;
                    } else {
                        layer.end_script = script;
                    }
                }
                Undefined
            }
            "layer_get_script_begin" | "layer_get_script_end" => {
                let selector = get(0);
                self.world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .and_then(|layer| {
                        if name == "layer_get_script_begin" {
                            layer.begin_script.clone()
                        } else {
                            layer.end_script.clone()
                        }
                    })
                    .unwrap_or(Int(-1))
            }

            // === Layer Sprite Elements ===
            "layer_sprite_create" => {
                let selector = get(0);
                let elem_id = self.world.alloc_element_id();
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    let sprite_elem = LayerSprite {
                        element_id: elem_id,
                        name: Arc::from(format!("sprite_{elem_id}")),
                        sprite: integer(3),
                        position: [num(1), num(2)],
                        scale: [1.0, 1.0],
                        tint: u32::MAX,
                        speed: 1.0,
                        per_step: true,
                        frame: 0.0,
                        angle: 0.0,
                    };
                    layer.push_sprite(sprite_elem);
                    Int(elem_id)
                } else {
                    Int(-1)
                }
            }
            "layer_sprite_get_id" => {
                let selector = get(0);
                let elem_name = text(1);
                let found = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .and_then(|layer| {
                        if let LayerData::Assets { sprites, .. } = &layer.data {
                            if let Some(s) = sprites.iter().find(|s| s.name.as_ref() == elem_name) {
                                return Some(s.element_id);
                            }
                        }
                        layer
                            .extra_sprites
                            .iter()
                            .find(|s| s.name.as_ref() == elem_name)
                            .map(|s| s.element_id)
                    })
                    .unwrap_or(-1);
                Int(found)
            }
            "layer_sprite_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    layer.remove_sprite(elem);
                }
                Undefined
            }
            "layer_sprite_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| layer.find_sprite(elem).is_some());
                Bool(exists)
            }
            "layer_sprite_change"
            | "layer_sprite_get_sprite"
            | "layer_sprite_index"
            | "layer_sprite_get_index"
            | "layer_sprite_speed"
            | "layer_sprite_get_speed"
            | "layer_sprite_xscale"
            | "layer_sprite_get_xscale"
            | "layer_sprite_yscale"
            | "layer_sprite_get_yscale"
            | "layer_sprite_angle"
            | "layer_sprite_get_angle"
            | "layer_sprite_blend"
            | "layer_sprite_get_blend"
            | "layer_sprite_alpha"
            | "layer_sprite_get_alpha"
            | "layer_sprite_x"
            | "layer_sprite_get_x"
            | "layer_sprite_y"
            | "layer_sprite_get_y" => {
                let elem = integer(0);
                let found = self
                    .world
                    .layers
                    .iter_mut()
                    .find_map(|layer| layer.find_sprite_mut(elem));
                let Some(sprite) = found else {
                    return Ok(if name.contains("_get_") { Int(-1) } else { Undefined });
                };
                match name {
                    "layer_sprite_change" => {
                        sprite.sprite = integer(1);
                        Undefined
                    }
                    "layer_sprite_get_sprite" => Int(sprite.sprite),
                    "layer_sprite_index" => {
                        sprite.frame = num(1);
                        Undefined
                    }
                    "layer_sprite_get_index" => Real(sprite.frame),
                    "layer_sprite_speed" => {
                        sprite.speed = num(1);
                        Undefined
                    }
                    "layer_sprite_get_speed" => Real(sprite.speed),
                    "layer_sprite_xscale" => {
                        sprite.scale[0] = num(1);
                        Undefined
                    }
                    "layer_sprite_get_xscale" => Real(sprite.scale[0]),
                    "layer_sprite_yscale" => {
                        sprite.scale[1] = num(1);
                        Undefined
                    }
                    "layer_sprite_get_yscale" => Real(sprite.scale[1]),
                    "layer_sprite_angle" => {
                        sprite.angle = num(1);
                        Undefined
                    }
                    "layer_sprite_get_angle" => Real(sprite.angle),
                    "layer_sprite_blend" => {
                        sprite.tint = (sprite.tint & 0xff00_0000) | (integer(1) as u32 & 0x00ff_ffff);
                        Undefined
                    }
                    "layer_sprite_get_blend" => Int((sprite.tint & 0x00ff_ffff) as i32),
                    "layer_sprite_alpha" => {
                        let a = (num(1).clamp(0.0, 1.0) * 255.0).round() as u32;
                        sprite.tint = (sprite.tint & 0x00ff_ffff) | (a << 24);
                        Undefined
                    }
                    "layer_sprite_get_alpha" => Real(f64::from(sprite.tint >> 24) / 255.0),
                    "layer_sprite_x" => {
                        sprite.position[0] = num(1);
                        Undefined
                    }
                    "layer_sprite_get_x" => Real(sprite.position[0]),
                    "layer_sprite_y" => {
                        sprite.position[1] = num(1);
                        Undefined
                    }
                    _ => Real(sprite.position[1]),
                }
            }

            // === Layer Background Elements ===
            "layer_background_create" => {
                let selector = get(0);
                let elem_id = self.world.alloc_element_id();
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    layer.data = LayerData::Background(Backdrop {
                        element_id: elem_id,
                        asset: integer(1),
                        legacy: false,
                        visible: true,
                        tiled: [false, false],
                        stretch: false,
                        scale: [1.0, 1.0],
                        tint: u32::MAX,
                        frame: 0.0,
                        speed: 0.0,
                        per_step: true,
                    });
                    Int(elem_id)
                } else {
                    Int(-1)
                }
            }
            "layer_background_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    if matches!(&layer.data, LayerData::Background(bg) if bg.element_id == elem || layer.id == elem) {
                        layer.data = LayerData::Empty;
                    }
                }
                Undefined
            }
            "layer_background_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| {
                        matches!(&layer.data, LayerData::Background(bg) if bg.element_id == elem || layer.id == elem)
                    });
                Bool(exists)
            }
            "layer_background_change"
            | "layer_background_sprite"
            | "layer_background_get_sprite"
            | "layer_background_htiled"
            | "layer_background_get_htiled"
            | "layer_background_vtiled"
            | "layer_background_get_vtiled"
            | "layer_background_stretch"
            | "layer_background_get_stretch"
            | "layer_background_blend"
            | "layer_background_get_blend"
            | "layer_background_alpha"
            | "layer_background_get_alpha"
            | "layer_background_index"
            | "layer_background_get_index"
            | "layer_background_speed"
            | "layer_background_get_speed"
            | "layer_background_xscale"
            | "layer_background_get_xscale"
            | "layer_background_yscale"
            | "layer_background_get_yscale" => {
                let elem = integer(0);
                let found = self.world.layers.iter_mut().find_map(|layer| match &mut layer.data {
                    LayerData::Background(bg) if bg.element_id == elem || layer.id == elem => {
                        Some(bg)
                    }
                    _ => None,
                });
                let Some(bg) = found else {
                    return Ok(if name.contains("_get_") { Int(-1) } else { Undefined });
                };
                match name {
                    "layer_background_change" | "layer_background_sprite" => {
                        bg.asset = integer(1);
                        Undefined
                    }
                    "layer_background_get_sprite" => Int(bg.asset),
                    "layer_background_htiled" => {
                        bg.tiled[0] = yes(1);
                        Undefined
                    }
                    "layer_background_get_htiled" => Bool(bg.tiled[0]),
                    "layer_background_vtiled" => {
                        bg.tiled[1] = yes(1);
                        Undefined
                    }
                    "layer_background_get_vtiled" => Bool(bg.tiled[1]),
                    "layer_background_stretch" => {
                        bg.stretch = yes(1);
                        Undefined
                    }
                    "layer_background_get_stretch" => Bool(bg.stretch),
                    "layer_background_blend" => {
                        bg.tint = (bg.tint & 0xff00_0000) | (integer(1) as u32 & 0x00ff_ffff);
                        Undefined
                    }
                    "layer_background_get_blend" => Int((bg.tint & 0x00ff_ffff) as i32),
                    "layer_background_alpha" => {
                        let a = (num(1).clamp(0.0, 1.0) * 255.0).round() as u32;
                        bg.tint = (bg.tint & 0x00ff_ffff) | (a << 24);
                        Undefined
                    }
                    "layer_background_get_alpha" => Real(f64::from(bg.tint >> 24) / 255.0),
                    "layer_background_index" => {
                        bg.frame = num(1);
                        Undefined
                    }
                    "layer_background_get_index" => Real(bg.frame),
                    "layer_background_speed" => {
                        bg.speed = num(1);
                        Undefined
                    }
                    "layer_background_get_speed" => Real(bg.speed),
                    "layer_background_xscale" => {
                        bg.scale[0] = num(1);
                        Undefined
                    }
                    "layer_background_get_xscale" => Real(bg.scale[0]),
                    "layer_background_yscale" => {
                        bg.scale[1] = num(1);
                        Undefined
                    }
                    _ => Real(bg.scale[1]),
                }
            }

            // === Layer Tile Elements ===
            "layer_tile_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| layer.find_tile(elem).is_some());
                Bool(exists)
            }
            "layer_tile_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    layer.remove_tile(elem);
                }
                Undefined
            }
            "layer_tile_visible"
            | "layer_tile_get_visible"
            | "layer_tile_alpha"
            | "layer_tile_get_alpha"
            | "layer_tile_blend"
            | "layer_tile_get_blend"
            | "layer_tile_x"
            | "layer_tile_get_x"
            | "layer_tile_y"
            | "layer_tile_get_y"
            | "layer_tile_xscale"
            | "layer_tile_get_xscale"
            | "layer_tile_yscale"
            | "layer_tile_get_yscale"
            | "layer_tile_region"
            | "layer_tile_get_region"
            | "layer_tile_change"
            | "layer_tile_get_sprite" => {
                let elem = integer(0);
                let found = self
                    .world
                    .layers
                    .iter_mut()
                    .find_map(|layer| layer.find_tile_mut(elem));
                let Some(tile) = found else {
                    return Ok(if name.contains("_get_") { Int(-1) } else { Undefined });
                };
                match name {
                    "layer_tile_visible" => {
                        tile.visible = yes(1);
                        Undefined
                    }
                    "layer_tile_get_visible" => Bool(tile.visible),
                    "layer_tile_alpha" => {
                        let a = (num(1).clamp(0.0, 1.0) * 255.0).round() as u32;
                        tile.tint = (tile.tint & 0x00ff_ffff) | (a << 24);
                        Undefined
                    }
                    "layer_tile_get_alpha" => Real(f64::from(tile.tint >> 24) / 255.0),
                    "layer_tile_blend" => {
                        tile.tint = (tile.tint & 0xff00_0000) | (integer(1) as u32 & 0x00ff_ffff);
                        Undefined
                    }
                    "layer_tile_get_blend" => Int((tile.tint & 0x00ff_ffff) as i32),
                    "layer_tile_x" => {
                        tile.position[0] = num(1);
                        Undefined
                    }
                    "layer_tile_get_x" => Real(tile.position[0]),
                    "layer_tile_y" => {
                        tile.position[1] = num(1);
                        Undefined
                    }
                    "layer_tile_get_y" => Real(tile.position[1]),
                    "layer_tile_xscale" => {
                        tile.scale[0] = num(1);
                        Undefined
                    }
                    "layer_tile_get_xscale" => Real(tile.scale[0]),
                    "layer_tile_yscale" => {
                        tile.scale[1] = num(1);
                        Undefined
                    }
                    "layer_tile_get_yscale" => Real(tile.scale[1]),
                    "layer_tile_region" => {
                        tile.region = [num(1), num(2), num(3), num(4)];
                        Undefined
                    }
                    "layer_tile_get_region" => {
                        Value::array(tile.region.into_iter().map(Real).collect())
                    }
                    "layer_tile_change" => {
                        tile.asset = integer(1);
                        Undefined
                    }
                    _ => Int(tile.asset),
                }
            }

            // === Extended Tilemap & Tile Data Built-ins ===
            "layer_tilemap_create" => {
                let selector = get(0);
                let elem_id = self.world.alloc_element_id();
                let w = integer(4).max(0) as usize;
                let h = integer(5).max(0) as usize;
                if w.saturating_mul(h) > 16 * 1024 * 1024 {
                    return Err(Error::new("tilemap dimensions exceed runtime limits"));
                }
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    layer.data = LayerData::TileMap(TileMap {
                        element_id: elem_id,
                        tileset: integer(3),
                        width: w,
                        height: h,
                        position: [num(1), num(2)],
                        cells: vec![0; w * h],
                        frame: None,
                    });
                    Int(elem_id)
                } else {
                    Int(-1)
                }
            }
            "layer_tilemap_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    if matches!(&layer.data, LayerData::TileMap(map) if map.element_id == elem || layer.id == elem) {
                        layer.data = LayerData::Empty;
                    }
                }
                Undefined
            }
            "layer_tilemap_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| {
                        matches!(&layer.data, LayerData::TileMap(map) if map.element_id == elem || layer.id == elem)
                    });
                Bool(exists)
            }
            "tilemap_tileset"
            | "tilemap_get_tile_width"
            | "tilemap_get_tile_height"
            | "tilemap_get_x"
            | "tilemap_get_y"
            | "tilemap_x"
            | "tilemap_y"
            | "tilemap_clear"
            | "tilemap_get_frame"
            | "tilemap_frame"
            | "tilemap_set_frame"
            | "tilemap_get_at_pixel"
            | "tilemap_set_at_pixel"
            | "tilemap_get_cell_x_at_pixel"
            | "tilemap_get_cell_y_at_pixel" => {
                let target = integer(0);
                let layer_pos = self
                    .world
                    .layers
                    .iter()
                    .find(|l| {
                        l.id == target
                            || matches!(&l.data, LayerData::TileMap(m) if m.element_id == target)
                    })
                    .map(|l| l.position)
                    .unwrap_or([0.0, 0.0]);
                let tileset_id = self
                    .world
                    .layers
                    .iter()
                    .find_map(|l| match &l.data {
                        LayerData::TileMap(m) if l.id == target || m.element_id == target => {
                            Some(m.tileset)
                        }
                        _ => None,
                    });
                let bg_info = tileset_id
                    .and_then(|ts| self.world.assets.graphics.background(ts))
                    .map(|bg| (bg.tile_size, bg.frames, bg.frame_us));
                let tile_size = bg_info.map(|(sz, _, _)| sz).unwrap_or([1, 1]);
                let ticks = self.world.ticks;
                let fps = self.world.fps.max(1.0);
                let map = self.world.layers.iter_mut().find_map(|l| match &mut l.data {
                    LayerData::TileMap(m) if l.id == target || m.element_id == target => Some(m),
                    _ => None,
                });
                let Some(map) = map else {
                    return Ok(Int(-1));
                };
                match name {
                    "tilemap_tileset" => {
                        map.tileset = integer(1);
                        Undefined
                    }
                    "tilemap_get_tile_width" => Int(tile_size[0] as i32),
                    "tilemap_get_tile_height" => Int(tile_size[1] as i32),
                    "tilemap_get_x" => Real(map.position[0]),
                    "tilemap_get_y" => Real(map.position[1]),
                    "tilemap_x" => {
                        map.position[0] = num(1);
                        Undefined
                    }
                    "tilemap_y" => {
                        map.position[1] = num(1);
                        Undefined
                    }
                    "tilemap_clear" => {
                        map.cells.fill(integer(1) as u32);
                        Undefined
                    }
                    "tilemap_get_frame" => {
                        let frame = if let Some(forced) = map.frame {
                            forced
                        } else if let Some((_, frames, frame_us)) = bg_info {
                            if frames == 0 || frame_us == 0 {
                                0
                            } else {
                                ((ticks as f64 * 1_000_000.0 / fps / frame_us as f64) as usize
                                    % frames as usize) as i32
                            }
                        } else {
                            0
                        };
                        Int(frame)
                    }
                    "tilemap_frame" | "tilemap_set_frame" => {
                        map.frame = Some(integer(1));
                        Undefined
                    }
                    "tilemap_get_cell_x_at_pixel" => {
                        let tw = f64::from(tile_size[0].max(1));
                        let cx = ((num(1) - layer_pos[0] - map.position[0]) / tw).floor() as i32;
                        Int(if cx >= 0 && (cx as usize) < map.width { cx } else { -1 })
                    }
                    "tilemap_get_cell_y_at_pixel" => {
                        let th = f64::from(tile_size[1].max(1));
                        let cy = ((num(2) - layer_pos[1] - map.position[1]) / th).floor() as i32;
                        Int(if cy >= 0 && (cy as usize) < map.height { cy } else { -1 })
                    }
                    "tilemap_get_at_pixel" => {
                        let tw = f64::from(tile_size[0].max(1));
                        let th = f64::from(tile_size[1].max(1));
                        let cx = ((num(1) - layer_pos[0] - map.position[0]) / tw).floor() as i32;
                        let cy = ((num(2) - layer_pos[1] - map.position[1]) / th).floor() as i32;
                        Int(map
                            .index(cx, cy)
                            .map(|off| map.cells[off] as i32)
                            .unwrap_or(-1))
                    }
                    _ => {
                        let tw = f64::from(tile_size[0].max(1));
                        let th = f64::from(tile_size[1].max(1));
                        let cx = ((num(2) - layer_pos[0] - map.position[0]) / tw).floor() as i32;
                        let cy = ((num(3) - layer_pos[1] - map.position[1]) / th).floor() as i32;
                        if let Some(off) = map.index(cx, cy) {
                            map.cells[off] = integer(1) as u32;
                            Bool(true)
                        } else {
                            Bool(false)
                        }
                    }
                }
            }
            "tile_get_empty" => Bool((integer(0) as u32 & 0x7ffff) == 0),
            "tile_get_index" => Int((integer(0) as u32 & 0x7ffff) as i32),
            "tile_get_mirror" => Bool((integer(0) as u32 & (1 << 28)) != 0),
            "tile_get_flip" => Bool((integer(0) as u32 & (1 << 29)) != 0),
            "tile_get_rotate" => Bool((integer(0) as u32 & (1 << 30)) != 0),
            "tile_set_empty" => Int((integer(0) as u32 & !0x7ffff) as i32),
            "tile_set_index" => {
                Int(((integer(0) as u32 & !0x7ffff) | (integer(1) as u32 & 0x7ffff)) as i32)
            }
            "tile_set_mirror" => {
                let bits = integer(0) as u32;
                Int(if yes(1) { bits | (1 << 28) } else { bits & !(1 << 28) } as i32)
            }
            "tile_set_flip" => {
                let bits = integer(0) as u32;
                Int(if yes(1) { bits | (1 << 29) } else { bits & !(1 << 29) } as i32)
            }
            "tile_set_rotate" => {
                let bits = integer(0) as u32;
                Int(if yes(1) { bits | (1 << 30) } else { bits & !(1 << 30) } as i32)
            }

            // === Texture & UV Built-ins ===
            "sprite_get_texture" => {
                let frame = if args.len() > 1 { num(1) } else { 0.0 };
                match self.world.assets.graphics.sprite_texture_ref(integer(0), frame) {
                    Some(tex) => Int(self.world.render.register_texture(tex)?),
                    None => Int(-1),
                }
            }
            "surface_get_texture" => {
                let surf_id = integer(0);
                if self.world.surface(surf_id).is_some()
                    || (surf_id == 0 && self.world.render.application_surface_enabled)
                {
                    Int(self.world.render.register_texture(TextureRef::Surface(surf_id))?)
                } else {
                    Int(-1)
                }
            }
            "background_get_texture" | "tileset_get_texture" => {
                match self.world.assets.graphics.background_texture_ref(integer(0)) {
                    Some(tex) => Int(self.world.render.register_texture(tex)?),
                    None => Int(-1),
                }
            }
            "font_get_texture" => {
                match self.world.assets.graphics.font_texture_ref(integer(0)) {
                    Some(tex) => Int(self.world.render.register_texture(tex)?),
                    None => Int(-1),
                }
            }
            "texture_get_uvs" => {
                let uvs = if let Some(tex) = self.world.render.resolve_texture(integer(0)) {
                    let surf_dims = match tex {
                        TextureRef::Surface(id) => self.world.surface(id).map(|s| s.dimensions()),
                        _ => None,
                    };
                    self.world.assets.graphics.texture_uvs(tex, surf_dims)
                } else {
                    [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]
                };
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "sprite_get_uvs" => {
                let frame = if args.len() > 1 { num(1) } else { 0.0 };
                let uvs = self
                    .world
                    .assets
                    .graphics
                    .sprite_uvs(integer(0), frame)
                    .unwrap_or([0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "background_get_uvs" => {
                let uvs = self
                    .world
                    .assets
                    .graphics
                    .background_texture_ref(integer(0))
                    .map(|tex| self.world.assets.graphics.texture_uvs(tex, None))
                    .unwrap_or([0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "font_get_uvs" => {
                let uvs = self
                    .world
                    .assets
                    .graphics
                    .font_texture_ref(integer(0))
                    .map(|tex| self.world.assets.graphics.texture_uvs(tex, None))
                    .unwrap_or([0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "texture_get_texel_width"
            | "texture_get_texel_height"
            | "texture_get_width"
            | "texture_get_height" => {
                let (sw, sh, tw, th) =
                    if let Some(tex) = self.world.render.resolve_texture(integer(0)) {
                        let surf_dims = match tex {
                            TextureRef::Surface(id) => {
                                self.world.surface(id).map(|s| s.dimensions())
                            }
                            _ => None,
                        };
                        self.world.assets.graphics.texture_dimensions(tex, surf_dims)
                    } else {
                        (0.0, 0.0, 1.0, 1.0)
                    };
                Real(match name {
                    "texture_get_texel_width" => 1.0 / tw.max(1.0),
                    "texture_get_texel_height" => 1.0 / th.max(1.0),
                    "texture_get_width" => sw / tw.max(1.0),
                    _ => sh / th.max(1.0),
                })
            }

            // === Primitives & Vertex Buffers ===
            "draw_primitive_begin" => {
                self.world.render.primitive = Some(PrimitiveBuilder {
                    kind: integer(0),
                    texture: None,
                    vertices: Vec::new(),
                });
                Undefined
            }
            "draw_primitive_begin_texture" => {
                let texture = self.world.render.resolve_texture(integer(1));
                self.world.render.primitive = Some(PrimitiveBuilder {
                    kind: integer(0),
                    texture,
                    vertices: Vec::new(),
                });
                Undefined
            }
            "draw_vertex" | "draw_vertex_color" | "draw_vertex_colour" => {
                let color = if name == "draw_vertex" {
                    self.world.color.rgba(self.world.alpha)
                } else {
                    Color(integer(2) as u32).rgba(num(3))
                };
                if let Some(prim) = self.world.render.primitive.as_mut() {
                    prim.vertices.push(PrimitiveVertex {
                        position: [num(0), num(1), 0.0],
                        uv: [0.0, 0.0],
                        color,
                        normal: [0.0, 0.0, 1.0],
                    });
                }
                Undefined
            }
            "draw_vertex_texture"
            | "draw_vertex_texture_color"
            | "draw_vertex_texture_colour" => {
                let color = if name == "draw_vertex_texture" {
                    self.world.color.rgba(self.world.alpha)
                } else {
                    Color(integer(4) as u32).rgba(num(5))
                };
                if let Some(prim) = self.world.render.primitive.as_mut() {
                    prim.vertices.push(PrimitiveVertex {
                        position: [num(0), num(1), 0.0],
                        uv: [num(2), num(3)],
                        color,
                        normal: [0.0, 0.0, 1.0],
                    });
                }
                Undefined
            }
            "draw_primitive_end" => {
                if let Some(prim) = self.world.render.primitive.take() {
                    self.world
                        .draw_primitives(prim.kind, &prim.vertices, prim.texture, true)?;
                }
                Undefined
            }
            "vertex_begin" => {
                let buf_id = integer(0);
                let fmt_id = integer(1);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.format = Some(fmt_id);
                    buf.frozen = false;
                    buf.vertices.clear();
                    buf.attr_index = 0;
                    buf.pending_pos = [0.0, 0.0, 0.0];
                    buf.pending_uv = [0.0, 0.0];
                    buf.pending_color = [255, 255, 255, 255];
                    buf.pending_normal = [0.0, 0.0, 1.0];
                }
                Undefined
            }
            "vertex_end" => Undefined,
            "vertex_freeze" => {
                if let Some(buf) = self.world.render.buffers.get_mut(&integer(0)) {
                    buf.frozen = true;
                }
                Undefined
            }
            "vertex_position" | "vertex_position_3d" => {
                let buf_id = integer(0);
                let z = if name == "vertex_position_3d" { num(3) } else { 0.0 };
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_pos = [num(1), num(2), z];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_texcoord" => {
                let buf_id = integer(0);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_uv = [num(1), num(2)];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_color" | "vertex_colour" => {
                let buf_id = integer(0);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_color = Color(integer(1) as u32).rgba(num(2));
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_argb" => {
                let buf_id = integer(0);
                let argb = integer(1) as u32;
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_color = [
                        ((argb >> 16) & 255) as u8,
                        ((argb >> 8) & 255) as u8,
                        (argb & 255) as u8,
                        ((argb >> 24) & 255) as u8,
                    ];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_normal" => {
                let buf_id = integer(0);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_normal = [num(1), num(2), num(3)];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_float1"
            | "vertex_float2"
            | "vertex_float3"
            | "vertex_float4"
            | "vertex_ubyte4" => {
                self.world.render.vertex_push_attr(integer(0));
                Undefined
            }
            "vertex_submit" => {
                let buf_id = integer(0);
                let kind = integer(1);
                let tex = self.world.render.resolve_texture(integer(2));
                if let Some(verts) = self
                    .world
                    .render
                    .buffers
                    .get(&buf_id)
                    .map(|b| b.vertices.clone())
                {
                    let world_mat = self.world.render.matrices[2];
                    let transformed: Vec<PrimitiveVertex> = if world_mat == IDENTITY_MATRIX {
                        verts
                    } else {
                        verts
                            .into_iter()
                            .map(|mut v| {
                                let [x, y, z] = v.position;
                                v.position = [
                                    x * world_mat[0] + y * world_mat[4] + z * world_mat[8] + world_mat[12],
                                    x * world_mat[1] + y * world_mat[5] + z * world_mat[9] + world_mat[13],
                                    x * world_mat[2] + y * world_mat[6] + z * world_mat[10] + world_mat[14],
                                ];
                                v
                            })
                            .collect()
                    };
                    self.world
                        .draw_primitives(kind, &transformed, tex, false)?;
                }
                Undefined
            }
            "vertex_get_number" => Int(self
                .world
                .render
                .buffers
                .get(&integer(0))
                .map(|b| b.vertices.len() as i32)
                .unwrap_or(0)),
            "vertex_get_buffer_size" => Int(self
                .world
                .render
                .buffers
                .get(&integer(0))
                .map(|b| (b.vertices.len() * 20) as i32)
                .unwrap_or(0)),

            // === Extended Drawing, Shapes, Sprites, Surfaces, Colors ===
            "draw_sprite_pos" => {
                let frame = if num(1) < 0.0 {
                    id.and_then(|id| self.world.instances.get(&id))
                        .map(|inst| inst.image_index)
                        .unwrap_or(0.0)
                } else {
                    num(1)
                };
                self.world.paint_sprite_pos(
                    integer(0),
                    frame,
                    [
                        [num(2), num(3)],
                        [num(4), num(5)],
                        [num(6), num(7)],
                        [num(8), num(9)],
                    ],
                    num(10),
                )?;
                Undefined
            }
            "draw_tilemap" => {
                let target = integer(0);
                let at = [num(1), num(2)];
                let map = self.world.layers.iter().find_map(|layer| match &layer.data {
                    LayerData::TileMap(m) if layer.id == target || m.element_id == target => {
                        Some(m.clone())
                    }
                    _ => None,
                });
                if let Some(map) = map {
                    let step = self.world.ticks;
                    let fps = self.world.fps;
                    self.world.draw_with(|graphics, canvas, shader| {
                        map.draw(graphics, canvas, at, step, fps, shader)
                    })?;
                }
                Undefined
            }
            "draw_tile" => {
                let tileset = integer(0);
                let bits = integer(1) as u32;
                let frame_arg = integer(2);
                let at = [num(3), num(4)];
                let tile_idx = bits & 0x7ffff;
                let color = self.world.color;
                let alpha = self.world.alpha;
                if tile_idx != 0 && bits != u32::MAX {
                    self.world.draw_with(|graphics, canvas, shader| {
                        let Some(bg) = graphics.background(tileset).filter(|bg| {
                            bg.columns > 0
                                && bg.frames > 0
                                && bg.tile_size[0] > 0
                                && bg.tile_size[1] > 0
                        }) else {
                            return Ok(());
                        };
                        let Some(page) = graphics.page_item(bg.page) else {
                            return Ok(());
                        };
                        let frame = (frame_arg.max(0) as usize) % bg.frames as usize;
                        let Some(&tile) =
                            bg.tiles.get(tile_idx as usize * bg.frames as usize + frame)
                        else {
                            return Ok(());
                        };
                        let w = f64::from(bg.tile_size[0]);
                        let h = f64::from(bg.tile_size[1]);
                        let xborder = f64::from(bg.border[0]);
                        let yborder = f64::from(bg.border[1]);
                        let sx = f64::from(tile % bg.columns)
                            * (w + xborder * 2.0 + f64::from(bg.separation[0]))
                            + xborder;
                        let sy = f64::from(tile / bg.columns)
                            * (h + yborder * 2.0 + f64::from(bg.separation[1]))
                            + yborder;
                        if let Some(part) = crate::graphics::page_region(page, [sx, sy, w, h]) {
                            let image = graphics.texture_image_view(part.texture)?;
                            let mut draw =
                                default_sprite_draw([at[0] + w * 0.5, at[1] + h * 0.5]);
                            draw.id = tileset;
                            draw.blend = color;
                            draw.alpha = alpha;
                            if bits & (1 << 28) != 0 {
                                draw.scale[0] = -1.0;
                            }
                            if bits & (1 << 29) != 0 {
                                draw.scale[1] = -1.0;
                            }
                            if bits & (1 << 30) != 0 {
                                draw.angle = -90.0;
                            }
                            canvas.blit_with_shader(image, &part, &draw, [w * 0.5, h * 0.5], shader);
                        }
                        Ok(())
                    })?;
                }
                Undefined
            }
            "draw_path" => {
                let path_id = integer(0);
                let (ox, oy, absolute) = (num(1), num(2), yes(3));
                let color = self.world.color;
                let alpha = self.world.alpha;
                if let Some(path) = self
                    .world
                    .assets
                    .paths
                    .get(path_id as usize)
                    .and_then(Option::as_ref)
                    .cloned()
                {
                    let pts = path.resolved_points();
                    if pts.len() >= 2 {
                        let shift = if absolute {
                            [0.0, 0.0]
                        } else {
                            [ox - pts[0][0], oy - pts[0][1]]
                        };
                        if let Some(canvas) = self.world.canvas_target() {
                            for w in pts.windows(2) {
                                canvas.line(
                                    [w[0][0] + shift[0], w[0][1] + shift[1]],
                                    [w[1][0] + shift[0], w[1][1] + shift[1]],
                                    color,
                                    alpha,
                                );
                            }
                            if path.closed {
                                let a = pts[pts.len() - 1];
                                let b = pts[0];
                                canvas.line(
                                    [a[0] + shift[0], a[1] + shift[1]],
                                    [b[0] + shift[0], b[1] + shift[1]],
                                    color,
                                    alpha,
                                );
                            }
                            if path.closed {
                                let last = path.points[path.points.len() - 1];
                                let first = path.points[0];
                                canvas.line(
                                    [last[0] + shift[0], last[1] + shift[1]],
                                    [first[0] + shift[0], first[1] + shift[1]],
                                    color,
                                    alpha,
                                );
                            }
                        }
                    }
                }
                Undefined
            }
            "draw_arrow" => {
                let (x1, y1, x2, y2, size) = (num(0), num(1), num(2), num(3), num(4));
                let color = self.world.color;
                let alpha = self.world.alpha;
                let rgba = color.rgba(alpha);
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.line([x1, y1], [x2, y2], color, alpha);
                    let dx = x2 - x1;
                    let dy = y2 - y1;
                    let len = dx.hypot(dy);
                    if len > 0.0 && size > 0.0 {
                        let ux = dx / len;
                        let uy = dy / len;
                        let px = -uy;
                        let py = ux;
                        let bx = x2 - ux * size;
                        let by = y2 - uy * size;
                        let half = size / 3.0;
                        canvas.polygon(
                            [
                                [x2, y2],
                                [bx + px * half, by + py * half],
                                [bx - px * half, by - py * half],
                            ],
                            [rgba; 3],
                            false,
                        );
                    }
                }
                Undefined
            }
            "draw_button" => {
                let (x1, y1, x2, y2, up) = (num(0), num(1), num(2), num(3), yes(4));
                let color = self.world.color;
                let alpha = self.world.alpha;
                if let Some(canvas) = self.world.canvas_target() {
                    let lo = [x1.min(x2), y1.min(y2)];
                    let hi = [x1.max(x2), y1.max(y2)];
                    canvas.rectangle(lo, [hi[0] + 1.0, hi[1] + 1.0], false, color, alpha);
                    let light = Color(0x00ff_ffff);
                    let dark = Color(0x0040_4040);
                    let (tl, br) = if up { (light, dark) } else { (dark, light) };
                    canvas.line(lo, [hi[0], lo[1]], tl, alpha);
                    canvas.line(lo, [lo[0], hi[1]], tl, alpha);
                    canvas.line([hi[0], lo[1]], hi, br, alpha);
                    canvas.line([lo[0], hi[1]], hi, br, alpha);
                }
                Undefined
            }
            "draw_set_circle_precision" => {
                let p = ((integer(0) + 2) / 4 * 4).clamp(4, 64);
                self.world.circle_precision = p;
                Undefined
            }
            "draw_get_circle_precision" => Int(self.world.circle_precision),
            "draw_getpixel" | "draw_getpixel_ext" => {
                let [r, g, b, a] = self
                    .world
                    .canvas_target()
                    .map(|c| c.pixel(integer(0), integer(1)))
                    .unwrap_or_default();
                Int(i32::from_le_bytes([
                    r,
                    g,
                    b,
                    if name.ends_with("_ext") { a } else { 0 },
                ]))
            }
            "screen_save" | "screen_save_part" => {
                if let Some(path) = self.world.file_path(&text(0)) {
                    if let Some(frame) = self.frame() {
                        let mut buf = Vec::new();
                        let ok = if name == "screen_save_part" {
                            frame
                                .crop([integer(1), integer(2), integer(3), integer(4)], false, false)
                                .and_then(|cropped| cropped.write_png(&mut buf))
                                .is_ok()
                        } else {
                            frame.write_png(&mut buf).is_ok()
                        };
                        if ok {
                            let _ = crate::vfs::write(&path, &buf);
                        }
                    }
                }
                Undefined
            }
            "draw_background"
            | "draw_background_ext"
            | "draw_background_stretched"
            | "draw_background_stretched_ext"
            | "draw_background_part"
            | "draw_background_part_ext" => {
                let bg_id = integer(0);
                if let Some([bw, bh]) = self.world.assets.graphics.background_size(bg_id) {
                    let [bw, bh] = [f64::from(bw), f64::from(bh)];
                    let mut draw = default_sprite_draw([num(1), num(2)]);
                    draw.id = bg_id;
                    draw.alpha = self.world.alpha;
                    let rect = match name {
                        "draw_background_part" | "draw_background_part_ext" => {
                            draw.position = [num(5), num(6)];
                            if name.ends_with("_ext") {
                                draw.scale = [num(7), num(8)];
                                draw.blend = Color(integer(9) as u32);
                                draw.alpha = num(10);
                            }
                            [num(1), num(2), num(3), num(4)]
                        }
                        "draw_background_stretched" | "draw_background_stretched_ext" => {
                            draw.scale = [num(3) / bw.max(1.0), num(4) / bh.max(1.0)];
                            if name.ends_with("_ext") {
                                draw.blend = Color(integer(5) as u32);
                                draw.alpha = num(6);
                            }
                            [0.0, 0.0, bw, bh]
                        }
                        "draw_background_ext" => {
                            draw.scale = [num(3), num(4)];
                            draw.angle = num(5);
                            draw.blend = Color(integer(6) as u32);
                            draw.alpha = num(7);
                            [0.0, 0.0, bw, bh]
                        }
                        _ => [0.0, 0.0, bw, bh],
                    };
                    self.world.paint_background(rect, draw)?;
                }
                Undefined
            }
            "draw_surface_general" | "draw_surface_tiled" | "draw_surface_tiled_ext" => {
                let surf_id = integer(0);
                if name == "draw_surface_general" {
                    let part = [num(1), num(2), num(3), num(4)];
                    let mut style = default_sprite_draw([num(5), num(6)]);
                    style.scale = [num(7), num(8)];
                    style.angle = num(9);
                    style.gradient = Some(Gradient {
                        colors: std::array::from_fn(|i| Color(integer(10 + i) as u32)),
                        rect: [0.0, 0.0, part[2], part[3]],
                    });
                    style.alpha = num(14);
                    self.world.surface_draw(surf_id, style, Some(part))?;
                } else {
                    let mut style = default_sprite_draw([num(1), num(2)]);
                    style.alpha = self.world.alpha;
                    if name.ends_with("_ext") {
                        style.scale = [num(3), num(4)];
                        let raw = integer(5) as u32;
                        // Match official GameMaker runner quirk where draw_surface_tiled_ext
                        // swaps the R and B channels of the blend colour (verified on
                        // DELTARUNE Ch5 obj_leafpetals: 0x327f4c renders as grey-teal
                        // RGB(50, 70, 76) instead of brownish-yellow RGB(76, 70, 50)).
                        let swapped = ((raw & 0x0000_00ff) << 16)
                            | (raw & 0x0000_ff00)
                            | ((raw & 0x00ff_0000) >> 16);
                        style.blend = Color(swapped);
                        style.alpha = num(6);
                    }
                    self.world.surface_draw_tiled(surf_id, style)?;
                }
                Undefined
            }
            "surface_copy" | "surface_copy_part" => {
                let dst = integer(0);
                let dx = num(1);
                let dy = num(2);
                let src = integer(3);
                let part = if name == "surface_copy_part" {
                    Some([num(4), num(5), num(6), num(7)])
                } else {
                    None
                };
                if self.world.render.set_target(dst) {
                    let prev_raster = self.world.render.raster;
                    let prev_shader = self.world.render.current_shader;
                    let prev_fog = self.world.render.fog;
                    self.world.render.raster = crate::raster::RasterState {
                        blend: false,
                        ..crate::raster::RasterState::default()
                    };
                    self.world.render.current_shader = -1;
                    self.world.render.fog = None;
                    let style = default_sprite_draw([dx, dy]);
                    let res = self.world.surface_draw(src, style, part);
                    self.world.render.raster = prev_raster;
                    self.world.render.current_shader = prev_shader;
                    self.world.render.fog = prev_fog;
                    self.world.render.reset_target();
                    res?;
                }
                Undefined
            }
            "surface_save" | "surface_save_part" => {
                let surf_id = integer(0);
                if let Some(path) = self.world.file_path(&text(1)) {
                    if let Some(surface) = self.world.surface(surf_id) {
                        let mut buf = Vec::new();
                        let ok = if name == "surface_save_part" {
                            surface
                                .crop([integer(2), integer(3), integer(4), integer(5)], false, false)
                                .and_then(|cropped| cropped.write_png(&mut buf))
                                .is_ok()
                        } else {
                            surface.write_png(&mut buf).is_ok()
                        };
                        if ok {
                            let _ = crate::vfs::write(&path, &buf);
                        }
                    }
                }
                Undefined
            }
            "surface_set_target_ext" => Bool(self.world.render.set_target(integer(1))),
            "application_surface_is_enabled" => Bool(self.world.render.application_surface_enabled),
            "application_get_position" => {
                let (w, h) = self.window_size();
                Value::array(vec![Int(0), Int(0), Int(w as i32), Int(h as i32)])
            }
            "draw_point_color" | "draw_point_colour" => {
                let a = [num(0), num(1)];
                let c = Color(integer(2) as u32);
                let alpha = self.world.alpha;
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.line(a, a, c, alpha);
                }
                Undefined
            }
            "draw_ellipse" | "draw_ellipse_color" | "draw_ellipse_colour" => {
                let a = [num(0), num(1)];
                let b = [num(2), num(3)];
                let alpha = self.world.alpha;
                let (colors, outline) = if name == "draw_ellipse" {
                    ([self.world.color.rgba(alpha); 2], yes(4))
                } else {
                    (
                        [
                            Color(integer(4) as u32).rgba(alpha),
                            Color(integer(5) as u32).rgba(alpha),
                        ],
                        yes(6),
                    )
                };
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.ellipse_color(a, b, outline, colors);
                }
                Undefined
            }
            "draw_roundrect"
            | "draw_roundrect_ext"
            | "draw_roundrect_color"
            | "draw_roundrect_colour"
            | "draw_roundrect_color_ext"
            | "draw_roundrect_colour_ext" => {
                let a = [num(0), num(1)];
                let b = [num(2), num(3)];
                let alpha = self.world.alpha;
                let (rx, ry, colors, outline) = match name {
                    "draw_roundrect" => (10.0, 10.0, [self.world.color.rgba(alpha); 2], yes(4)),
                    "draw_roundrect_ext" => {
                        (num(4), num(5), [self.world.color.rgba(alpha); 2], yes(6))
                    }
                    "draw_roundrect_color" | "draw_roundrect_colour" => (
                        10.0,
                        10.0,
                        [
                            Color(integer(4) as u32).rgba(alpha),
                            Color(integer(5) as u32).rgba(alpha),
                        ],
                        yes(6),
                    ),
                    _ => (
                        num(4),
                        num(5),
                        [
                            Color(integer(6) as u32).rgba(alpha),
                            Color(integer(7) as u32).rgba(alpha),
                        ],
                        yes(8),
                    ),
                };
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.roundrect_color(a, b, rx, ry, outline, colors);
                }
                Undefined
            }
            "draw_healthbar" => {
                let (x1, y1, x2, y2) = (num(0), num(1), num(2), num(3));
                let amount = (num(4) / 100.0).clamp(0.0, 1.0);
                let backcol = Color(integer(5) as u32);
                let mincol = integer(6);
                let maxcol = integer(7);
                let direction = integer(8);
                let showback = yes(9);
                let showborder = yes(10);
                let alpha = self.world.alpha;
                let fillcol = Color(merge_rgb(mincol, maxcol, amount) as u32);
                if let Some(canvas) = self.world.canvas_target() {
                    let lo = [x1.min(x2), y1.min(y2)];
                    let hi = [x1.max(x2) + 1.0, y1.max(y2) + 1.0];
                    if showback {
                        canvas.rectangle(lo, hi, false, backcol, alpha);
                    }
                    if amount > 0.0 {
                        let [l, t, r, b] = match direction {
                            1 => [hi[0] - (hi[0] - lo[0]) * amount, lo[1], hi[0], hi[1]],
                            2 => [lo[0], lo[1], hi[0], lo[1] + (hi[1] - lo[1]) * amount],
                            3 => [lo[0], hi[1] - (hi[1] - lo[1]) * amount, hi[0], hi[1]],
                            _ => [lo[0], lo[1], lo[0] + (hi[0] - lo[0]) * amount, hi[1]],
                        };
                        canvas.rectangle([l, t], [r, b], false, fillcol, alpha);
                    }
                    if showborder {
                        canvas.rectangle(lo, [x1.max(x2), y1.max(y2)], true, Color::BLACK, alpha);
                    }
                }
                Undefined
            }
            "make_color_hsv" | "make_colour_hsv" => {
                let h = (num(0).rem_euclid(256.0) / 256.0) * 6.0;
                let s = (num(1) / 255.0).clamp(0.0, 1.0);
                let v = (num(2) / 255.0).clamp(0.0, 1.0);
                let c = v * s;
                let x = c * (1.0 - (h % 2.0 - 1.0).abs());
                let m = v - c;
                let (r, g, b) = match h as i32 {
                    0 => (c, x, 0.0),
                    1 => (x, c, 0.0),
                    2 => (0.0, c, x),
                    3 => (0.0, x, c),
                    4 => (x, 0.0, c),
                    _ => (c, 0.0, x),
                };
                let byte = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as i32;
                Int(byte(r) | (byte(g) << 8) | (byte(b) << 16))
            }
            "color_get_hue"
            | "colour_get_hue"
            | "color_get_saturation"
            | "colour_get_saturation"
            | "color_get_value"
            | "colour_get_value" => {
                let c = integer(0);
                let r = f64::from(c & 255) / 255.0;
                let g = f64::from((c >> 8) & 255) / 255.0;
                let b = f64::from((c >> 16) & 255) / 255.0;
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                let delta = max - min;
                if name.ends_with("_value") {
                    Int((max * 255.0).round() as i32)
                } else if name.ends_with("_saturation") {
                    Int(if max == 0.0 {
                        0
                    } else {
                        ((delta / max) * 255.0).round() as i32
                    })
                } else {
                    let h = if delta == 0.0 {
                        0.0
                    } else if max == r {
                        ((g - b) / delta).rem_euclid(6.0)
                    } else if max == g {
                        (b - r) / delta + 2.0
                    } else {
                        (r - g) / delta + 4.0
                    };
                    Int(((h / 6.0) * 255.0).round() as i32)
                }
            }
            "sprite_get_bbox_left"
            | "sprite_get_bbox_top"
            | "sprite_get_bbox_right"
            | "sprite_get_bbox_bottom"
            | "sprite_get_bbox_mode" => {
                let Some(sprite) = self.world.assets.graphics.sprite(integer(0)) else {
                    return Ok(Int(0));
                };
                Int(match name {
                    "sprite_get_bbox_left" => sprite.bounds[0],
                    "sprite_get_bbox_top" => sprite.bounds[1],
                    "sprite_get_bbox_right" => sprite.bounds[2],
                    "sprite_get_bbox_bottom" => sprite.bounds[3],
                    _ => sprite.bbox_mode as i32,
                })
            }
            "sprite_set_bbox" => {
                self.world.assets.graphics.set_sprite_bbox(
                    integer(0),
                    [integer(1), integer(2), integer(3), integer(4)],
                )?;
                Undefined
            }
            "sprite_duplicate" => Int(self.world.assets.graphics.duplicate_sprite(integer(0))?),
            "font_get_name"
            | "font_get_fontname"
            | "font_get_size"
            | "font_get_bold"
            | "font_get_italic"
            | "font_get_first"
            | "font_get_last" => {
                let font = self
                    .world
                    .assets
                    .graphics
                    .fonts
                    .get(integer(0) as usize)
                    .and_then(Option::as_ref);
                match (name, font) {
                    ("font_get_name", Some(crate::fonts::Font::Atlas { name, .. })) => {
                        Text(name.clone())
                    }
                    ("font_get_fontname", Some(crate::fonts::Font::Atlas { font_name, .. })) => {
                        Text(font_name.clone())
                    }
                    ("font_get_size", Some(crate::fonts::Font::Atlas { size, .. })) => Real(*size),
                    ("font_get_bold", Some(crate::fonts::Font::Atlas { bold, .. })) => Bool(*bold),
                    ("font_get_italic", Some(crate::fonts::Font::Atlas { italic, .. })) => {
                        Bool(*italic)
                    }
                    ("font_get_first", Some(crate::fonts::Font::Atlas { first, .. })) => {
                        Int(*first as i32)
                    }
                    ("font_get_last", Some(crate::fonts::Font::Atlas { last, .. })) => {
                        Int(*last as i32)
                    }
                    ("font_get_name" | "font_get_fontname", _) => Text(Arc::from("")),
                    ("font_get_bold" | "font_get_italic", _) => Bool(false),
                    _ => Int(0),
                }
            }

            // === Matrices, Shaders, GPU State ===
            "matrix_build" => {
                let m = build_matrix(
                    [num(0), num(1), num(2)],
                    [num(3), num(4), num(5)],
                    [num(6), num(7), num(8)],
                );
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_lookat" => {
                let m = build_lookat(
                    [num(0), num(1), num(2)],
                    [num(3), num(4), num(5)],
                    [num(6), num(7), num(8)],
                );
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_projection_ortho" => {
                let (w, h, zn, zf) = (num(0), num(1), num(2), num(3));
                let dz = (zf - zn).max(f64::EPSILON);
                let m = [
                    2.0 / w.max(f64::EPSILON), 0.0, 0.0, 0.0,
                    0.0, 2.0 / h.max(f64::EPSILON), 0.0, 0.0,
                    0.0, 0.0, 1.0 / dz, 0.0,
                    0.0, 0.0, -zn / dz, 1.0,
                ];
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_projection_perspective" => {
                let (w, h, zn, zf) = (num(0), num(1), num(2), num(3));
                let dz = (zf - zn).max(f64::EPSILON);
                let m = [
                    2.0 * zn / w.max(f64::EPSILON), 0.0, 0.0, 0.0,
                    0.0, 2.0 * zn / h.max(f64::EPSILON), 0.0, 0.0,
                    0.0, 0.0, zf / dz, 1.0,
                    0.0, 0.0, -zn * zf / dz, 0.0,
                ];
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_projection_perspective_fov" => {
                let (fov, aspect, zn, zf) = (num(0), num(1), num(2), num(3));
                let ys = 1.0 / (fov.to_radians() * 0.5).tan().max(f64::EPSILON);
                let xs = ys / aspect.max(f64::EPSILON);
                let dz = (zf - zn).max(f64::EPSILON);
                let m = [
                    xs, 0.0, 0.0, 0.0,
                    0.0, ys, 0.0, 0.0,
                    0.0, 0.0, zf / dz, 1.0,
                    0.0, 0.0, -zn * zf / dz, 0.0,
                ];
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_get" => {
                let slot = (integer(0) as usize).min(2);
                Value::array(self.world.render.matrices[slot].into_iter().map(Real).collect())
            }
            "matrix_set" => {
                let slot = (integer(0) as usize).min(2);
                self.world.render.matrices[slot] = array_matrix(&get(1))?;
                self.sync_active_canvas_matrices();
                Undefined
            }
            "matrix_transform_vertex" => {
                let m = array_matrix(&get(0))?;
                let (x, y, z) = (num(1), num(2), num(3));
                let w = if args.len() > 4 { num(4) } else { 1.0 };
                let ox = x * m[0] + y * m[4] + z * m[8] + w * m[12];
                let oy = x * m[1] + y * m[5] + z * m[9] + w * m[13];
                let oz = x * m[2] + y * m[6] + z * m[10] + w * m[14];
                if args.len() > 4 {
                    let ow = x * m[3] + y * m[7] + z * m[11] + w * m[15];
                    Value::array(vec![Real(ox), Real(oy), Real(oz), Real(ow)])
                } else {
                    Value::array(vec![Real(ox), Real(oy), Real(oz)])
                }
            }
            "matrix_inverse" => {
                let m = array_matrix(&get(0))?;
                Value::array(invert_matrix(m).into_iter().map(Real).collect())
            }
            "matrix_stack_push" => {
                let m = array_matrix(&get(0))?;
                let top = self
                    .world
                    .render
                    .matrix_stack
                    .last()
                    .copied()
                    .unwrap_or(IDENTITY_MATRIX);
                self.world.render.matrix_stack.push(mul_matrix(m, top));
                Undefined
            }
            "matrix_stack_pop" => {
                self.world.render.matrix_stack.pop();
                Undefined
            }
            "matrix_stack_top" => Value::array(
                self.world
                    .render
                    .matrix_stack
                    .last()
                    .copied()
                    .unwrap_or(IDENTITY_MATRIX)
                    .into_iter()
                    .map(Real)
                    .collect(),
            ),
            "matrix_stack_set" => {
                let m = array_matrix(&get(0))?;
                if let Some(top) = self.world.render.matrix_stack.last_mut() {
                    *top = m;
                } else {
                    self.world.render.matrix_stack.push(m);
                }
                Undefined
            }
            "matrix_stack_clear" => {
                self.world.render.matrix_stack.clear();
                Undefined
            }
            "matrix_stack_is_empty" => Bool(self.world.render.matrix_stack.is_empty()),
            "shader_set" => {
                self.world.render.current_shader = integer(0);
                Undefined
            }
            "shader_set_uniform_f" => {
                let handle = integer(0);
                let vals: Vec<f64> = args.iter().skip(1).map(Value::real).collect();
                self.world.render.set_uniform_f(handle, vals);
                Undefined
            }
            "shader_set_uniform_f_array" => {
                let handle = integer(0);
                if let Array(items) = get(1) {
                    let vals: Vec<f64> = items.borrow().iter().map(Value::real).collect();
                    self.world.render.set_uniform_f(handle, vals);
                }
                Undefined
            }
            "shader_set_uniform_i" => {
                let handle = integer(0);
                let vals: Vec<f64> = args.iter().skip(1).map(|v| f64::from(v.id())).collect();
                self.world.render.set_uniform_f(handle, vals);
                Undefined
            }
            "shader_set_uniform_i_array" => {
                let handle = integer(0);
                if let Array(items) = get(1) {
                    let vals: Vec<f64> =
                        items.borrow().iter().map(|v| f64::from(v.id())).collect();
                    self.world.render.set_uniform_f(handle, vals);
                }
                Undefined
            }
            "shader_set_uniform_matrix" => {
                let handle = integer(0);
                let m = self.world.render.matrices[2];
                self.world.render.set_uniform_f(handle, m.to_vec());
                Undefined
            }
            "shader_set_uniform_matrix_array" => {
                let handle = integer(0);
                if let Array(items) = get(1) {
                    let vals: Vec<f64> = items.borrow().iter().map(Value::real).collect();
                    self.world.render.set_uniform_f(handle, vals);
                }
                Undefined
            }
            "texture_set_stage" => {
                let sampler = integer(0);
                if let Some(tex) = self.world.render.resolve_texture(integer(1)) {
                    self.world.render.set_sampler(sampler, tex);
                }
                Undefined
            }
            "gpu_set_texfilter_ext" | "gpu_set_tex_filter" | "gpu_set_tex_filter_ext" => {
                let idx = usize::from(name.ends_with("_ext"));
                self.world.render.raster.linear = yes(idx);
                Undefined
            }
            "gpu_get_texfilter_ext" | "gpu_get_tex_filter" | "gpu_get_tex_filter_ext" => {
                Bool(self.world.render.raster.linear)
            }
            "gpu_set_texrepeat"
            | "gpu_set_tex_repeat"
            | "gpu_set_texrepeat_ext"
            | "gpu_set_tex_repeat_ext"
            | "texture_set_repeat" => {
                let idx = usize::from(name.ends_with("_ext"));
                self.world.render.raster.repeat = yes(idx);
                Undefined
            }
            "gpu_get_texrepeat"
            | "gpu_get_tex_repeat"
            | "gpu_get_texrepeat_ext"
            | "gpu_get_tex_repeat_ext" => Bool(self.world.render.raster.repeat),
            "texture_set_blending" => {
                self.world.render.raster.blend = yes(0);
                Undefined
            }
            "gpu_set_ztestenable" | "d3d_set_hidden" => {
                self.world.render.raster.ztest = yes(0);
                Undefined
            }
            "gpu_get_ztestenable" => Bool(self.world.render.raster.ztest),
            "gpu_set_zwriteenable" | "d3d_set_zwriteenable" => {
                self.world.render.raster.zwrite = yes(0);
                Undefined
            }
            "gpu_get_zwriteenable" => Bool(self.world.render.raster.zwrite),
            "gpu_set_cullmode" | "d3d_set_culling" => {
                self.world.render.raster.cullmode = integer(0);
                Undefined
            }
            "gpu_get_cullmode" => Int(self.world.render.raster.cullmode),
            "d3d_set_lighting" | "draw_set_lighting" => Undefined,
            "gpu_push_state" => {
                let entry = (self.world.render.raster, self.world.render.fog);
                self.world.render.state_stack.push(entry);
                Undefined
            }
            "gpu_pop_state" => {
                if let Some((raster, fog)) = self.world.render.state_stack.pop() {
                    self.world.render.raster = raster;
                    self.world.render.fog = fog;
                }
                Undefined
            }
            "gpu_get_state" => {
                let r = self.world.render.raster;
                let fog = self.world.render.fog;
                let mut map = DsMap::default();
                let mut put = |k: &str, v: Value| {
                    map.set(Value::Text(Arc::from(k)), v);
                };
                put("blendenable", Bool(r.blend));
                put("srcblend", Int(i32::from(r.factors[0])));
                put("destblend", Int(i32::from(r.factors[1])));
                put("srcblendalpha", Int(i32::from(r.factors[2])));
                put("destblendalpha", Int(i32::from(r.factors[3])));
                put(
                    "sepalphaenable",
                    Bool(r.factors[0] != r.factors[2] || r.factors[1] != r.factors[3]),
                );
                put("blendequation", Int(i32::from(r.equations[0])));
                put("blendequationalpha", Int(i32::from(r.equations[1])));
                put(
                    "colorwriteenable",
                    Int(i32::from(r.color_mask[0])
                        | (i32::from(r.color_mask[1]) << 1)
                        | (i32::from(r.color_mask[2]) << 2)
                        | (i32::from(r.color_mask[3]) << 3)),
                );
                put("alphatestenable", Bool(r.alpha_test));
                put("alphatestref", Int(i32::from(r.alpha_ref)));
                put("texfilter", Bool(r.linear));
                put("texrepeat", Bool(r.repeat));
                put("ztestenable", Bool(r.ztest));
                put("zwriteenable", Bool(r.zwrite));
                put("cullmode", Int(r.cullmode));
                put("fogenable", Bool(fog.is_some_and(|f| f.enabled)));
                put("fogcolor", Int(fog.map(|f| f.color.0 as i32).unwrap_or(0)));
                put("fogstart", Real(fog.map(|f| f.start).unwrap_or(0.0)));
                put("fogend", Real(fog.map(|f| f.end).unwrap_or(0.0)));
                Int(self.data.create(DataStructure::Map(map))?)
            }
            "gpu_set_state" => {
                if let Some(DataStructure::Map(map)) = self.data.entries.get(&integer(0)) {
                    let find = |k: &str| map.get(&Value::Text(Arc::from(k))).cloned();
                    let r = &mut self.world.render.raster;
                    if let Some(v) = find("blendenable") {
                        r.blend = v.truth();
                    }
                    let sep = find("sepalphaenable").is_some_and(|v| v.truth());
                    if let Some(v) = find("srcblend") {
                        r.factors[0] = v.id().clamp(0, 255) as u8;
                        if !sep {
                            r.factors[2] = r.factors[0];
                        }
                    }
                    if let Some(v) = find("destblend") {
                        r.factors[1] = v.id().clamp(0, 255) as u8;
                        if !sep {
                            r.factors[3] = r.factors[1];
                        }
                    }
                    if sep {
                        if let Some(v) = find("srcblendalpha") {
                            r.factors[2] = v.id().clamp(0, 255) as u8;
                        }
                        if let Some(v) = find("destblendalpha") {
                            r.factors[3] = v.id().clamp(0, 255) as u8;
                        }
                    }
                    if let Some(v) = find("blendequation") {
                        r.equations[0] = v.id().clamp(0, 255) as u8;
                    }
                    if let Some(v) = find("blendequationalpha") {
                        r.equations[1] = v.id().clamp(0, 255) as u8;
                    }
                    if let Some(v) = find("colorwriteenable") {
                        let bits = v.id();
                        r.color_mask = [
                            (bits & 1) != 0,
                            (bits & 2) != 0,
                            (bits & 4) != 0,
                            (bits & 8) != 0,
                        ];
                    }
                    if let Some(v) = find("alphatestenable") {
                        r.alpha_test = v.truth();
                    }
                    if let Some(v) = find("alphatestref") {
                        r.alpha_ref = v.id().clamp(0, 255) as u8;
                    }
                    if let Some(v) = find("texfilter") {
                        r.linear = v.truth();
                    }
                    if let Some(v) = find("texrepeat") {
                        r.repeat = v.truth();
                    }
                    if let Some(v) = find("ztestenable") {
                        r.ztest = v.truth();
                    }
                    if let Some(v) = find("zwriteenable") {
                        r.zwrite = v.truth();
                    }
                    if let Some(v) = find("cullmode") {
                        r.cullmode = v.id();
                    }
                    if let Some(v) = find("fogenable") {
                        if v.truth() {
                            let col = find("fogcolor").map(|c| c.id() as u32).unwrap_or(0);
                            let start = find("fogstart").map(|n| n.real()).unwrap_or(0.0);
                            let end = find("fogend").map(|n| n.real()).unwrap_or(0.0);
                            self.world.render.fog = Some(Fog {
                                enabled: true,
                                color: Color(col),
                                start,
                                end,
                            });
                        } else {
                            self.world.render.fog = None;
                        }
                    }
                }
                Undefined
            }

            // === Views, Cameras, Window & Display ===
            "view_get_visible"
            | "view_get_xport"
            | "view_get_yport"
            | "view_get_wport"
            | "view_get_hport" => {
                let var = match name {
                    "view_get_visible" => "view_visible",
                    "view_get_xport" => "view_xport",
                    "view_get_yport" => "view_yport",
                    "view_get_wport" => "view_wport",
                    _ => "view_hport",
                };
                if let Some(Array(values)) = self.world.get_builtin_var(var) {
                    values
                        .borrow()
                        .get(integer(0) as usize)
                        .cloned()
                        .unwrap_or(Int(0))
                } else {
                    Int(0)
                }
            }
            "view_set_visible"
            | "view_set_xport"
            | "view_set_yport"
            | "view_set_wport"
            | "view_set_hport" => {
                let var = match name {
                    "view_set_visible" => "view_visible",
                    "view_set_xport" => "view_xport",
                    "view_set_yport" => "view_yport",
                    "view_set_wport" => "view_wport",
                    _ => "view_hport",
                };
                if let Some(arr) = self.world.get_builtin_var(var) {
                    let _ = array_set(&arr, integer(0).max(0) as usize, get(1));
                }
                Undefined
            }
            "view_get_surface_id" => Int(self.world.view_surface_id(integer(0) as usize)),
            "view_set_surface_id" => {
                self.world.set_view_surface_id(integer(0) as usize, integer(1));
                Undefined
            }
            "camera_apply" => {
                let cid = integer(0);
                self.world.render.active_camera = cid;
                if let Some(cam) = self.world.render.cameras.get(&cid).cloned() {
                    if let Some(vm) = cam.view_matrix {
                        self.world.render.matrices[0] = vm;
                    }
                    if let Some(pm) = cam.projection_matrix {
                        self.world.render.matrices[1] = pm;
                    }
                    self.sync_active_canvas_matrices();
                }
                Undefined
            }
            "camera_get_active" => Int(self.world.render.active_camera),
            "camera_get_default" => Int(self.world.render.default_camera),
            "camera_set_default" => {
                self.world.render.default_camera = integer(0);
                Undefined
            }
            "camera_set_update_script"
            | "camera_set_begin_script"
            | "camera_set_end_script" => {
                let script = match get(1) {
                    Undefined => None,
                    Int(n) if n < 0 => None,
                    Real(n) if n < 0.0 => None,
                    v => Some(v),
                };
                if let Ok(cam) = self.world.render.camera_mut(integer(0)) {
                    match name {
                        "camera_set_update_script" => cam.update_script = script,
                        "camera_set_begin_script" => cam.begin_script = script,
                        _ => cam.end_script = script,
                    }
                }
                Undefined
            }
            "camera_get_update_script"
            | "camera_get_begin_script"
            | "camera_get_end_script" => {
                self.world
                    .render
                    .cameras
                    .get(&integer(0))
                    .and_then(|cam| match name {
                        "camera_get_update_script" => cam.update_script.clone(),
                        "camera_get_begin_script" => cam.begin_script.clone(),
                        _ => cam.end_script.clone(),
                    })
                    .unwrap_or(Int(-1))
            }
            "window_center"
            | "window_set_position"
            | "window_set_cursor"
            | "display_reset" => Undefined,
            "window_set_rectangle" => {
                self.world.render.window_size = Some((
                    integer(2).clamp(1, 8192) as u32,
                    integer(3).clamp(1, 8192) as u32,
                ));
                Undefined
            }
            "window_get_x" | "window_get_y" | "window_get_cursor" => Int(0),
            "window_mouse_get_x" | "window_views_mouse_get_x" | "device_mouse_x"
            | "device_mouse_x_to_gui" => Real(self.world.input.mouse_pos[0]),
            "window_mouse_get_y" | "window_views_mouse_get_y" | "device_mouse_y"
            | "device_mouse_y_to_gui" => Real(self.world.input.mouse_pos[1]),
            "window_has_focus" => Bool(true),
            "display_get_frequency" => Int(60),
            "display_get_dpi_x" | "display_get_dpi_y" => Int(96),

            // === Geometry, Collisions, Motion & Instances ===
            "point_in_rectangle" => {
                let (px, py) = (num(0), num(1));
                let (x1, y1, x2, y2) = (num(2), num(3), num(4), num(5));
                Bool(
                    px >= x1.min(x2)
                        && px <= x1.max(x2)
                        && py >= y1.min(y2)
                        && py <= y1.max(y2),
                )
            }
            "point_in_circle" => {
                Bool((num(0) - num(2)).hypot(num(1) - num(3)) <= num(4))
            }
            "point_in_triangle" => {
                let (px, py) = (num(0), num(1));
                let (x1, y1, x2, y2, x3, y3) = (num(2), num(3), num(4), num(5), num(6), num(7));
                let d1 = (px - x2) * (y1 - y2) - (x1 - x2) * (py - y2);
                let d2 = (px - x3) * (y2 - y3) - (x2 - x3) * (py - y3);
                let d3 = (px - x1) * (y3 - y1) - (x3 - x1) * (py - y1);
                let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
                let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
                Bool(!(has_neg && has_pos))
            }
            "rectangle_in_rectangle" => {
                let (sx1, sy1, sx2, sy2) = (num(0).min(num(2)), num(1).min(num(3)), num(0).max(num(2)), num(1).max(num(3)));
                let (dx1, dy1, dx2, dy2) = (num(4).min(num(6)), num(5).min(num(7)), num(4).max(num(6)), num(5).max(num(7)));
                if sx2 < dx1 || sx1 > dx2 || sy2 < dy1 || sy1 > dy2 {
                    Int(0)
                } else if sx1 >= dx1 && sx2 <= dx2 && sy1 >= dy1 && sy2 <= dy2 {
                    Int(1)
                } else {
                    Int(2)
                }
            }
            "collision_circle" | "collision_ellipse" | "collision_line" => {
                let (shape, selector, prec_arg, exclude_arg) = match name {
                    "collision_circle" => (
                        CollisionShape::Circle([num(0), num(1)], num(2).abs()),
                        selector_arg(3),
                        4,
                        5,
                    ),
                    "collision_ellipse" => (
                        CollisionShape::Ellipse([
                            num(0).min(num(2)),
                            num(1).min(num(3)),
                            num(0).max(num(2)) + 1.0,
                            num(1).max(num(3)) + 1.0,
                        ]),
                        selector_arg(4),
                        5,
                        6,
                    ),
                    _ => (
                        CollisionShape::Line([num(0), num(1)], [num(2), num(3)]),
                        selector_arg(4),
                        5,
                        6,
                    ),
                };
                let precise = yes(prec_arg);
                let exclude = if yes(exclude_arg) { id } else { None };
                Int(self
                    .world
                    .collision_shape(shape, selector, exclude, precise)
                    .unwrap_or(-4))
            }
            "instance_nearest" | "instance_furthest" => {
                let (px, py, selector) = (num(0), num(1), selector_arg(2));
                let furthest = name == "instance_furthest";
                let mut best: Option<(i32, f64)> = None;
                for candidate in self.world.select(selector) {
                    if let Some(inst) = self.world.instances.get(&candidate) {
                        let d2 = (inst.x - px).powi(2) + (inst.y - py).powi(2);
                        if best.is_none_or(|(_, bd)| if furthest { d2 > bd } else { d2 < bd }) {
                            best = Some((candidate, d2));
                        }
                    }
                }
                Int(best.map(|(cid, _)| cid).unwrap_or(-4))
            }
            "distance_to_point" => {
                let dist = id
                    .and_then(|id| {
                        let inst = self.world.instances.get(&id)?;
                        Some(
                            self.world
                                .instance_bounds(inst, [inst.x, inst.y])
                                .unwrap_or([inst.x, inst.y, inst.x, inst.y]),
                        )
                    })
                    .map(|[l, t, r, b]| {
                        let dx = (l - num(0)).max(0.0).max(num(0) - r);
                        let dy = (t - num(1)).max(0.0).max(num(1) - b);
                        dx.hypot(dy)
                    })
                    .unwrap_or(0.0);
                Real(dist)
            }
            "motion_set" | "motion_add" | "move_towards_point" => {
                if let Some(id) = id {
                    if name == "motion_set" {
                        self.world
                            .set_instance_field(id, InstField::Direction, Real(num(0)))?;
                        self.world
                            .set_instance_field(id, InstField::Speed, Real(num(1)))?;
                    } else if name == "motion_add" {
                        if let Some((cur_h, cur_v)) =
                            self.world.instances.get(&id).map(|i| (i.hspeed, i.vspeed))
                        {
                            let (sin, cos) = num(0).to_radians().sin_cos();
                            self.world.set_instance_field(
                                id,
                                InstField::HSpeed,
                                Real(cur_h + cos * num(1)),
                            )?;
                            self.world.set_instance_field(
                                id,
                                InstField::VSpeed,
                                Real(cur_v - sin * num(1)),
                            )?;
                        }
                    } else if let Some((x, y)) =
                        self.world.instances.get(&id).map(|i| (i.x, i.y))
                    {
                        let dir = (y - num(1))
                            .atan2(num(0) - x)
                            .to_degrees()
                            .rem_euclid(360.0);
                        self.world
                            .set_instance_field(id, InstField::Direction, Real(dir))?;
                        self.world
                            .set_instance_field(id, InstField::Speed, Real(num(2)))?;
                    }
                }
                Undefined
            }
            "place_snapped" => {
                let (h, v) = (num(0), num(1));
                let snapped = id
                    .and_then(|id| self.world.instances.get(&id))
                    .is_some_and(|inst| {
                        (h <= 0.0 || (inst.x % h).abs() < 1e-6)
                            && (v <= 0.0 || (inst.y % v).abs() < 1e-6)
                    });
                Bool(snapped)
            }
            "move_snap" => {
                let (h, v) = (num(0), num(1));
                if let Some(inst) = id.and_then(|id| self.world.instances.get_mut(&id)) {
                    if h > 0.0 {
                        inst.x = (inst.x / h).round() * h;
                    }
                    if v > 0.0 {
                        inst.y = (inst.y / v).round() * v;
                    }
                }
                Undefined
            }
            "move_random" => {
                let (h, v) = (num(0).max(1.0), num(1).max(1.0));
                if let (Some(id), Some(room)) = (id, self.world.room_asset()) {
                    let (rw, rh) = (f64::from(room.width), f64::from(room.height));
                    let cols = ((rw / h).floor() as u32).max(1);
                    let rows = ((rh / v).floor() as u32).max(1);
                    for _ in 0..100 {
                        let nx = f64::from(self.rng.next() % cols) * h;
                        let ny = f64::from(self.rng.next() % rows) * v;
                        let free = self
                            .world
                            .instance_collision(id, [nx, ny], -3, true)
                            .is_none();
                        if free {
                            if let Some(inst) = self.world.instances.get_mut(&id) {
                                inst.x = nx;
                                inst.y = ny;
                            }
                            break;
                        }
                    }
                }
                Undefined
            }
            "move_wrap" => {
                let (hor, vert, margin) = (yes(0), yes(1), num(2));
                if let (Some(id), Some(room)) = (id, self.world.room_asset()) {
                    let (rw, rh) = (f64::from(room.width), f64::from(room.height));
                    if let Some(inst) = self.world.instances.get_mut(&id) {
                        if hor {
                            if inst.x < -margin {
                                inst.x = rw + margin;
                            } else if inst.x > rw + margin {
                                inst.x = -margin;
                            }
                        }
                        if vert {
                            if inst.y < -margin {
                                inst.y = rh + margin;
                            } else if inst.y > rh + margin {
                                inst.y = -margin;
                            }
                        }
                    }
                }
                Undefined
            }
            "move_contact_solid" | "move_contact_all" => {
                let solid_only = name == "move_contact_solid";
                let dir = num(0);
                let maxdist = if num(1) < 0.0 { 1000.0 } else { num(1) };
                if let Some(id) = id {
                    let (sin, cos) = dir.to_radians().sin_cos();
                    let (dx, dy) = (cos, -sin);
                    if let Some((mut x, mut y)) = self.world.instances.get(&id).map(|i| (i.x, i.y))
                    {
                        let steps = maxdist.ceil().clamp(0.0, 4096.0) as i32;
                        for _ in 0..steps {
                            let (nx, ny) = (x + dx, y + dy);
                            let hit = self
                                .world
                                .instance_collision(id, [nx, ny], -3, solid_only)
                                .is_some();
                            if hit {
                                break;
                            }
                            x = nx;
                            y = ny;
                        }
                        if let Some(inst) = self.world.instances.get_mut(&id) {
                            inst.x = x;
                            inst.y = y;
                        }
                    }
                }
                Undefined
            }
            "move_outside_solid" | "move_outside_all" => {
                let solid_only = name == "move_outside_solid";
                let dir = num(0);
                let maxdist = if num(1) < 0.0 { 1000.0 } else { num(1) };
                if let Some(id) = id {
                    let (sin, cos) = dir.to_radians().sin_cos();
                    let (dx, dy) = (cos, -sin);
                    if let Some((mut x, mut y)) = self.world.instances.get(&id).map(|i| (i.x, i.y))
                    {
                        let steps = maxdist.ceil().clamp(0.0, 4096.0) as i32;
                        for _ in 0..steps {
                            let hit = self
                                .world
                                .instance_collision(id, [x, y], -3, solid_only)
                                .is_some();
                            if !hit {
                                break;
                            }
                            x += dx;
                            y += dy;
                        }
                        if let Some(inst) = self.world.instances.get_mut(&id) {
                            inst.x = x;
                            inst.y = y;
                        }
                    }
                }
                Undefined
            }
            "move_bounce_solid" | "move_bounce_all" => {
                let solid_only = name == "move_bounce_solid";
                if let Some(id) = id {
                    if let Some((x, y, h, v)) = self
                        .world
                        .instances
                        .get(&id)
                        .map(|i| (i.x, i.y, i.hspeed, i.vspeed))
                    {
                        let hit_h = self
                            .world
                            .instance_collision(id, [x + h, y], -3, solid_only)
                            .is_some();
                        let hit_v = self
                            .world
                            .instance_collision(id, [x, y + v], -3, solid_only)
                            .is_some();
                        if hit_h {
                            self.world
                                .set_instance_field(id, InstField::HSpeed, Real(-h))?;
                        }
                        if hit_v {
                            self.world
                                .set_instance_field(id, InstField::VSpeed, Real(-v))?;
                        }
                    }
                }
                Undefined
            }
            "mp_linear_step" | "mp_linear_step_object" => {
                let (gx, gy, step_size) = (num(0), num(1), num(2));
                let (selector, solid_only) = if name == "mp_linear_step_object" {
                    (integer(3), false)
                } else {
                    (-3, !yes(3))
                };
                let mut reached = false;
                if let Some(id) = id {
                    if let Some((x, y)) = self.world.instances.get(&id).map(|i| (i.x, i.y)) {
                        let dx = gx - x;
                        let dy = gy - y;
                        let dist = dx.hypot(dy);
                        if dist <= step_size {
                            let blocked = self
                                .world
                                .instance_collision(id, [gx, gy], selector, solid_only)
                                .is_some();
                            if !blocked {
                                if let Some(inst) = self.world.instances.get_mut(&id) {
                                    inst.x = gx;
                                    inst.y = gy;
                                }
                                reached = true;
                            }
                        } else if dist > 0.0 {
                            let nx = x + dx * (step_size / dist);
                            let ny = y + dy * (step_size / dist);
                            let blocked = self
                                .world
                                .instance_collision(id, [nx, ny], selector, solid_only)
                                .is_some();
                            if !blocked {
                                if let Some(inst) = self.world.instances.get_mut(&id) {
                                    inst.x = nx;
                                    inst.y = ny;
                                }
                            }
                        }
                    }
                }
                Bool(reached)
            }
            "event_perform_object" => {
                if let Some(id) = id {
                    let other = match context.other {
                        Receiver::Instance(other) => other,
                        _ => id,
                    };
                    let ctx = Context {
                        this: Receiver::Instance(id),
                        other: Receiver::Instance(other),
                        event: None,
                    };
                    self.dispatch_from(ctx, integer(0), integer(1) as u32, integer(2) as u32, depth)?;
                }
                Undefined
            }

            // === Extended Strings, Arrays, Data Structures, Structs, Files, Audio, Misc ===
            "string_digits" => Text(Arc::from(
                text(0).chars().filter(char::is_ascii_digit).collect::<String>(),
            )),
            "string_letters" => Text(Arc::from(
                text(0).chars().filter(char::is_ascii_alphabetic).collect::<String>(),
            )),
            "string_lettersdigits" => Text(Arc::from(
                text(0).chars().filter(char::is_ascii_alphanumeric).collect::<String>(),
            )),
            "string_count" => {
                let needle = text(0);
                let hay = text(1);
                Int(if needle.is_empty() { 0 } else { hay.matches(&needle).count() as i32 })
            }
            "string_pos_ext" | "string_last_pos_ext" => {
                let needle = text(0);
                let hay = text(1);
                let start = integer(2).max(1) as usize - 1;
                let byte = hay.char_indices().nth(start).map(|p| p.0).unwrap_or(hay.len());
                let found = if name == "string_pos_ext" {
                    hay[byte..].find(&needle).map(|i| byte + i)
                } else {
                    hay[..byte].rfind(&needle)
                };
                Int(found.map(|i| hay[..i].chars().count() as i32 + 1).unwrap_or(0))
            }
            "string_byte_at" => Int(text(0)
                .as_bytes()
                .get(integer(1).saturating_sub(1) as usize)
                .copied()
                .unwrap_or(0) as i32),
            "string_ext" => Text(Arc::from(format_string(&text(0), &get(1))?)),
            "string_join" => {
                let sep = text(0);
                let parts: Vec<String> = args.iter().skip(1).map(Value::to_string).collect();
                Text(Arc::from(parts.join(&sep)))
            }
            "string_join_ext" => {
                let sep = text(0);
                if let Array(items) = get(1) {
                    let parts: Vec<String> = items.borrow().iter().map(Value::to_string).collect();
                    Text(Arc::from(parts.join(&sep)))
                } else {
                    Text(Arc::from(""))
                }
            }
            "string_trim_start" => Text(Arc::from(text(0).trim_start())),
            "string_trim_end" => Text(Arc::from(text(0).trim_end())),
            "string_split_ext" => {
                let source = text(0);
                let delims: Vec<String> = match get(1) {
                    Array(items) => items.borrow().iter().map(Value::to_string).collect(),
                    other => vec![other.to_string()],
                };
                let remove_empty = yes(2);
                let max_splits = if args.len() > 3 {
                    integer(3).max(0) as usize
                } else {
                    usize::MAX
                };
                let mut parts: Vec<String> = Vec::new();
                let mut cur = String::new();
                let mut i = 0;
                let bytes = source.as_bytes();
                while i < bytes.len() {
                    let rest = &source[i..];
                    if parts.len() < max_splits {
                        if let Some(d) = delims.iter().find(|d| !d.is_empty() && rest.starts_with(d.as_str())) {
                            if !remove_empty || !cur.is_empty() {
                                parts.push(std::mem::take(&mut cur));
                            }
                            i += d.len();
                            continue;
                        }
                    }
                    if let Some(ch) = rest.chars().next() {
                        cur.push(ch);
                        i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if !remove_empty || !cur.is_empty() {
                    parts.push(cur);
                }
                Value::array(parts.into_iter().map(|p| Text(Arc::from(p))).collect())
            }
            "string_foreach" => {
                let source = text(0);
                let func = get(1);
                let chars: Vec<char> = source.chars().collect();
                let start = if args.len() > 2 {
                    integer(2).max(1) as usize - 1
                } else {
                    0
                };
                let count = if args.len() > 3 {
                    integer(3).max(0) as usize
                } else {
                    chars.len().saturating_sub(start)
                };
                for (offset, ch) in chars.into_iter().skip(start).take(count).enumerate() {
                    self.call_value(
                        func.clone(),
                        context.this.value(),
                        context,
                        vec![Text(Arc::from(ch.to_string())), Int((start + offset + 1) as i32)],
                        depth + 1,
                    )?;
                }
                Undefined
            }
            "string_concat_ext" => {
                if let Array(items) = get(0) {
                    let borrowed = items.borrow();
                    let offset = if args.len() > 1 {
                        integer(1).max(0) as usize
                    } else {
                        0
                    };
                    let length = if args.len() > 2 {
                        integer(2).max(0) as usize
                    } else {
                        borrowed.len().saturating_sub(offset)
                    };
                    let out: String = borrowed
                        .iter()
                        .skip(offset)
                        .take(length)
                        .map(Value::to_string)
                        .collect();
                    Text(Arc::from(out))
                } else {
                    Text(Arc::from(""))
                }
            }
            "string_set_byte_at" => {
                let mut bytes = text(0).into_bytes();
                let idx = integer(1).saturating_sub(1) as usize;
                let byte = integer(2) as u8;
                if idx < bytes.len() {
                    bytes[idx] = byte;
                }
                Text(Arc::from(String::from_utf8_lossy(&bytes).into_owned()))
            }
            "ansi_char" => Text(Arc::from(char::from(integer(0) as u8).to_string())),
            "array_equals" => match (get(0), get(1)) {
                (Array(a), Array(b)) => {
                    let (a, b) = (a.borrow(), b.borrow());
                    Bool(
                        a.len() == b.len()
                            && a.iter()
                                .zip(b.iter())
                                .all(|(x, y)| x.equal(y, self.epsilon)),
                    )
                }
                _ => Bool(false),
            },
            "array_insert" => {
                if let Array(items) = get(0) {
                    let mut items = items.borrow_mut();
                    let idx = array_index(get(1).integer())?.min(items.len());
                    for (i, val) in args.into_iter().skip(2).enumerate() {
                        items.insert(idx + i, val);
                    }
                }
                Undefined
            }
            "array_reverse" => {
                if let Array(items) = get(0) {
                    let mut out = items.borrow().clone();
                    out.reverse();
                    Value::array(out)
                } else {
                    Value::array(Vec::new())
                }
            }
            "array_get_index" => {
                if let Array(items) = get(0) {
                    let needle = get(1);
                    Int(items
                        .borrow()
                        .iter()
                        .position(|v| v.equal(&needle, self.epsilon))
                        .map(|i| i as i32)
                        .unwrap_or(-1))
                } else {
                    Int(-1)
                }
            }
            "array_contains" => {
                if let Array(items) = get(0) {
                    let needle = get(1);
                    Bool(items.borrow().iter().any(|v| v.equal(&needle, self.epsilon)))
                } else {
                    Bool(false)
                }
            }
            "array_concat" => {
                let mut out = Vec::new();
                for arg in args {
                    if let Array(items) = arg {
                        out.extend(items.borrow().iter().cloned());
                    }
                }
                Value::array(out)
            }
            "array_first" => match get(0) {
                Array(items) => items.borrow().first().cloned().unwrap_or(Undefined),
                _ => Undefined,
            },
            "array_last" => match get(0) {
                Array(items) => items.borrow().last().cloned().unwrap_or(Undefined),
                _ => Undefined,
            },
            "ds_list_copy" => {
                let src = self.data.list(integer(1))?.clone();
                *self.data.list(integer(0))? = src;
                Undefined
            }
            "ds_list_sort" => {
                let asc = yes(1);
                let list = self.data.list(integer(0))?;
                list.nested.clear();
                list.items.sort_by(|a, b| {
                    let ord = a.gml_cmp(b);
                    if asc { ord } else { ord.reverse() }
                });
                Undefined
            }
            "ds_list_shuffle" => {
                let len = self.data.list(integer(0))?.items.len();
                let mut swaps = Vec::with_capacity(len);
                for i in (1..len).rev() {
                    swaps.push((i, self.rng.next() as usize % (i + 1)));
                }
                let list = self.data.list(integer(0))?;
                list.nested.clear();
                for (i, j) in swaps {
                    list.items.swap(i, j);
                }
                Undefined
            }
            "ds_map_copy" => {
                let src = self.data.map(integer(1))?.clone();
                *self.data.map(integer(0))? = src;
                Undefined
            }
            "ds_map_keys_to_array" => {
                let map = self.data.map(integer(0))?;
                Value::array(map.iter().map(|(k, _, _)| k.clone()).collect())
            }
            "ds_map_values_to_array" => {
                let map = self.data.map(integer(0))?;
                Value::array(map.iter().map(|(_, v, _)| v.clone()).collect())
            }
            "ds_grid_create" => {
                let w = integer(0).max(0) as usize;
                let h = integer(1).max(0) as usize;
                if w.saturating_mul(h) > ARRAY_LIMIT {
                    return Err(Error::new("ds_grid too large"));
                }
                Int(self.data.create(DataStructure::Grid {
                    width: w,
                    height: h,
                    cells: vec![Int(0); w * h],
                })?)
            }
            "ds_grid_destroy" | "ds_stack_destroy" | "ds_queue_destroy" => {
                self.data.entries.remove(&integer(0));
                Undefined
            }
            "ds_grid_copy" => {
                let (sw, sh, scells) = self.data.grid_clone(integer(1))?;
                let (dw, dh, dcells) = self.data.grid(integer(0))?;
                *dw = sw;
                *dh = sh;
                *dcells = scells;
                Undefined
            }
            "ds_grid_set_grid_region"
            | "ds_grid_add_grid_region"
            | "ds_grid_multiply_grid_region" => {
                let (sw, sh, scells) = self.data.grid_clone(integer(1))?;
                let (dw, dh, dcells) = self.data.grid(integer(0))?;
                if sw > 0 && sh > 0 && *dw > 0 && *dh > 0 {
                    let (sx1, sx2) = (integer(2).min(integer(4)), integer(2).max(integer(4)));
                    let (sy1, sy2) = (integer(3).min(integer(5)), integer(3).max(integer(5)));
                    let (dx0, dy0) = (integer(6), integer(7));
                    for y in sy1..=sy2 {
                        let dy = dy0 + (y - sy1);
                        if y < 0 || y as usize >= sh || dy < 0 || dy as usize >= *dh {
                            continue;
                        }
                        for x in sx1..=sx2 {
                            let dx = dx0 + (x - sx1);
                            if x < 0 || x as usize >= sw || dx < 0 || dx as usize >= *dw {
                                continue;
                            }
                            let sv = &scells[y as usize * sw + x as usize];
                            let d_idx = dy as usize * *dw + dx as usize;
                            match name {
                                "ds_grid_set_grid_region" => dcells[d_idx] = sv.clone(),
                                "ds_grid_add_grid_region" => {
                                    dcells[d_idx] = Real(dcells[d_idx].real() + sv.real());
                                }
                                _ => {
                                    dcells[d_idx] = Real(dcells[d_idx].real() * sv.real());
                                }
                            }
                        }
                    }
                }
                Undefined
            }
            "ds_grid_shuffle" => {
                let len = self.data.grid(integer(0))?.2.len();
                let mut swaps = Vec::with_capacity(len);
                for i in (1..len).rev() {
                    swaps.push((i, self.rng.next() as usize % (i + 1)));
                }
                let (_, _, cells) = self.data.grid(integer(0))?;
                for (i, j) in swaps {
                    cells.swap(i, j);
                }
                Undefined
            }
            "ds_grid_width"
            | "ds_grid_height"
            | "ds_grid_clear"
            | "ds_grid_get"
            | "ds_grid_set"
            | "ds_grid_set_pre"
            | "ds_grid_set_post"
            | "ds_grid_add"
            | "ds_grid_multiply"
            | "ds_grid_set_region"
            | "ds_grid_add_region"
            | "ds_grid_multiply_region"
            | "ds_grid_set_disk"
            | "ds_grid_add_disk"
            | "ds_grid_multiply_disk"
            | "ds_grid_get_sum"
            | "ds_grid_get_mean"
            | "ds_grid_get_min"
            | "ds_grid_get_max"
            | "ds_grid_get_disk_sum"
            | "ds_grid_get_disk_mean"
            | "ds_grid_get_disk_min"
            | "ds_grid_get_disk_max"
            | "ds_grid_value_exists"
            | "ds_grid_value_x"
            | "ds_grid_value_y"
            | "ds_grid_value_disk_exists"
            | "ds_grid_value_disk_x"
            | "ds_grid_value_disk_y"
            | "ds_grid_sort"
            | "ds_grid_write"
            | "ds_grid_read"
            | "ds_grid_resize" => {
                let eps = self.epsilon;
                let (w, h, cells) = self.data.grid(integer(0))?;
                let clamp_region = |x1: i32, y1: i32, x2: i32, y2: i32, w: usize, h: usize| -> Option<(usize, usize, usize, usize)> {
                    if w == 0 || h == 0 {
                        return None;
                    }
                    let lo_x = x1.min(x2);
                    let hi_x = x1.max(x2);
                    let lo_y = y1.min(y2);
                    let hi_y = y1.max(y2);
                    if hi_x < 0 || hi_y < 0 || lo_x >= w as i32 || lo_y >= h as i32 {
                        return None;
                    }
                    Some((
                        lo_x.max(0) as usize,
                        lo_y.max(0) as usize,
                        (hi_x as usize).min(w - 1),
                        (hi_y as usize).min(h - 1),
                    ))
                };
                match name {
                    "ds_grid_width" => Int(*w as i32),
                    "ds_grid_height" => Int(*h as i32),
                    "ds_grid_clear" => {
                        cells.fill(get(1));
                        Undefined
                    }
                    "ds_grid_get" => {
                        let (x, y) = (integer(1), integer(2));
                        if x >= 0 && y >= 0 && (x as usize) < *w && (y as usize) < *h {
                            cells[y as usize * *w + x as usize].clone()
                        } else {
                            Int(0)
                        }
                    }
                    "ds_grid_set" | "ds_grid_set_pre" | "ds_grid_set_post" => {
                        let (x, y) = (integer(1), integer(2));
                        let new_val = get(3);
                        let old_val = if x >= 0 && y >= 0 && (x as usize) < *w && (y as usize) < *h {
                            std::mem::replace(&mut cells[y as usize * *w + x as usize], new_val.clone())
                        } else {
                            Int(0)
                        };
                        if name == "ds_grid_set_post" {
                            old_val
                        } else if name == "ds_grid_set_pre" {
                            new_val
                        } else {
                            Undefined
                        }
                    }
                    "ds_grid_add" | "ds_grid_multiply" => {
                        let (x, y) = (integer(1), integer(2));
                        if x >= 0 && y >= 0 && (x as usize) < *w && (y as usize) < *h {
                            let idx = y as usize * *w + x as usize;
                            let v = get(3);
                            if name == "ds_grid_add" {
                                if let (Text(a), Text(b)) = (&cells[idx], &v) {
                                    cells[idx] = Text(Arc::from(format!("{a}{b}")));
                                } else {
                                    cells[idx] = Real(cells[idx].real() + v.real());
                                }
                            } else {
                                cells[idx] = Real(cells[idx].real() * v.real());
                            }
                        }
                        Undefined
                    }
                    "ds_grid_set_region" | "ds_grid_add_region" | "ds_grid_multiply_region" => {
                        if let Some((x1, y1, x2, y2)) =
                            clamp_region(integer(1), integer(2), integer(3), integer(4), *w, *h)
                        {
                            let val = get(5);
                            for y in y1..=y2 {
                                for x in x1..=x2 {
                                    let idx = y * *w + x;
                                    match name {
                                        "ds_grid_set_region" => cells[idx] = val.clone(),
                                        "ds_grid_add_region" => {
                                            cells[idx] = Real(cells[idx].real() + val.real());
                                        }
                                        _ => cells[idx] = Real(cells[idx].real() * val.real()),
                                    }
                                }
                            }
                        }
                        Undefined
                    }
                    "ds_grid_set_disk" | "ds_grid_add_disk" | "ds_grid_multiply_disk" => {
                        let (cx, cy, r) = (num(1), num(2), num(3).abs());
                        let r2 = r * r;
                        let val = get(4);
                        if let Some((x1, y1, x2, y2)) = clamp_region(
                            (cx - r).floor() as i32,
                            (cy - r).floor() as i32,
                            (cx + r).ceil() as i32,
                            (cy + r).ceil() as i32,
                            *w,
                            *h,
                        ) {
                            for y in y1..=y2 {
                                let dy = y as f64 - cy;
                                for x in x1..=x2 {
                                    let dx = x as f64 - cx;
                                    if dx * dx + dy * dy <= r2 {
                                        let idx = y * *w + x;
                                        match name {
                                            "ds_grid_set_disk" => cells[idx] = val.clone(),
                                            "ds_grid_add_disk" => {
                                                cells[idx] = Real(cells[idx].real() + val.real());
                                            }
                                            _ => cells[idx] = Real(cells[idx].real() * val.real()),
                                        }
                                    }
                                }
                            }
                        }
                        Undefined
                    }
                    "ds_grid_get_sum"
                    | "ds_grid_get_mean"
                    | "ds_grid_get_min"
                    | "ds_grid_get_max" => {
                        let Some((x1, y1, x2, y2)) =
                            clamp_region(integer(1), integer(2), integer(3), integer(4), *w, *h)
                        else {
                            return Ok(Real(0.0));
                        };
                        let mut sum = 0.0;
                        let mut count = 0usize;
                        let mut best_min = f64::INFINITY;
                        let mut best_max = f64::NEG_INFINITY;
                        for y in y1..=y2 {
                            for x in x1..=x2 {
                                let v = cells[y * *w + x].real();
                                sum += v;
                                best_min = best_min.min(v);
                                best_max = best_max.max(v);
                                count += 1;
                            }
                        }
                        Real(match name {
                            "ds_grid_get_sum" => sum,
                            "ds_grid_get_mean" => {
                                if count > 0 { sum / count as f64 } else { 0.0 }
                            }
                            "ds_grid_get_min" => {
                                if count > 0 { best_min } else { 0.0 }
                            }
                            _ => {
                                if count > 0 { best_max } else { 0.0 }
                            }
                        })
                    }
                    "ds_grid_get_disk_sum"
                    | "ds_grid_get_disk_mean"
                    | "ds_grid_get_disk_min"
                    | "ds_grid_get_disk_max" => {
                        let (cx, cy, r) = (num(1), num(2), num(3).abs());
                        let r2 = r * r;
                        let Some((x1, y1, x2, y2)) = clamp_region(
                            (cx - r).floor() as i32,
                            (cy - r).floor() as i32,
                            (cx + r).ceil() as i32,
                            (cy + r).ceil() as i32,
                            *w,
                            *h,
                        ) else {
                            return Ok(Real(0.0));
                        };
                        let mut sum = 0.0;
                        let mut count = 0usize;
                        let mut best_min = f64::INFINITY;
                        let mut best_max = f64::NEG_INFINITY;
                        for y in y1..=y2 {
                            let dy = y as f64 - cy;
                            for x in x1..=x2 {
                                let dx = x as f64 - cx;
                                if dx * dx + dy * dy <= r2 {
                                    let v = cells[y * *w + x].real();
                                    sum += v;
                                    best_min = best_min.min(v);
                                    best_max = best_max.max(v);
                                    count += 1;
                                }
                            }
                        }
                        Real(match name {
                            "ds_grid_get_disk_sum" => sum,
                            "ds_grid_get_disk_mean" => {
                                if count > 0 { sum / count as f64 } else { 0.0 }
                            }
                            "ds_grid_get_disk_min" => {
                                if count > 0 { best_min } else { 0.0 }
                            }
                            _ => {
                                if count > 0 { best_max } else { 0.0 }
                            }
                        })
                    }
                    "ds_grid_value_exists" | "ds_grid_value_x" | "ds_grid_value_y" => {
                        let target = get(5);
                        let mut found = None;
                        if let Some((x1, y1, x2, y2)) =
                            clamp_region(integer(1), integer(2), integer(3), integer(4), *w, *h)
                        {
                            'outer: for y in y1..=y2 {
                                for x in x1..=x2 {
                                    if cells[y * *w + x].equal(&target, eps) {
                                        found = Some((x as i32, y as i32));
                                        break 'outer;
                                    }
                                }
                            }
                        }
                        match name {
                            "ds_grid_value_exists" => Bool(found.is_some()),
                            "ds_grid_value_x" => Int(found.map(|(x, _)| x).unwrap_or(-1)),
                            _ => Int(found.map(|(_, y)| y).unwrap_or(-1)),
                        }
                    }
                    "ds_grid_value_disk_exists"
                    | "ds_grid_value_disk_x"
                    | "ds_grid_value_disk_y" => {
                        let (cx, cy, r) = (num(1), num(2), num(3).abs());
                        let r2 = r * r;
                        let target = get(4);
                        let mut found = None;
                        if let Some((x1, y1, x2, y2)) = clamp_region(
                            (cx - r).floor() as i32,
                            (cy - r).floor() as i32,
                            (cx + r).ceil() as i32,
                            (cy + r).ceil() as i32,
                            *w,
                            *h,
                        ) {
                            'outer_d: for y in y1..=y2 {
                                let dy = y as f64 - cy;
                                for x in x1..=x2 {
                                    let dx = x as f64 - cx;
                                    if dx * dx + dy * dy <= r2
                                        && cells[y * *w + x].equal(&target, eps)
                                    {
                                        found = Some((x as i32, y as i32));
                                        break 'outer_d;
                                    }
                                }
                            }
                        }
                        match name {
                            "ds_grid_value_disk_exists" => Bool(found.is_some()),
                            "ds_grid_value_disk_x" => Int(found.map(|(x, _)| x).unwrap_or(-1)),
                            _ => Int(found.map(|(_, y)| y).unwrap_or(-1)),
                        }
                    }
                    "ds_grid_sort" => {
                        let col = integer(1) as usize;
                        let asc = yes(2);
                        if *w > 0 && *h > 1 && col < *w {
                            let mut row_indices: Vec<usize> = (0..*h).collect();
                            row_indices.sort_by(|&a, &b| {
                                let ord = cells[a * *w + col].gml_cmp(&cells[b * *w + col]);
                                if asc { ord } else { ord.reverse() }
                            });
                            let mut sorted = Vec::with_capacity(cells.len());
                            for r in row_indices {
                                sorted.extend_from_slice(&cells[r * *w..(r + 1) * *w]);
                            }
                            *cells = sorted;
                        }
                        Undefined
                    }
                    "ds_grid_write" => Text(Arc::from(serialize_ds_grid(*w, *h, cells))),
                    "ds_grid_read" => {
                        deserialize_ds_grid(&text(1), w, h, cells);
                        Undefined
                    }
                    _ => {
                        let nw = integer(1).max(0) as usize;
                        let nh = integer(2).max(0) as usize;
                        if nw.saturating_mul(nh) > ARRAY_LIMIT {
                            return Err(Error::new("ds_grid too large"));
                        }
                        let mut new_cells = vec![Int(0); nw * nh];
                        for y in 0..(*h).min(nh) {
                            for x in 0..(*w).min(nw) {
                                new_cells[y * nw + x] = cells[y * *w + x].clone();
                            }
                        }
                        *w = nw;
                        *h = nh;
                        *cells = new_cells;
                        Undefined
                    }
                }
            }
            "ds_stack_create" => Int(self.data.create(DataStructure::Stack(Vec::new()))?),
            "ds_stack_copy" => {
                let src = self.data.stack(integer(1))?.clone();
                *self.data.stack(integer(0))? = src;
                Undefined
            }
            "ds_stack_clear"
            | "ds_stack_size"
            | "ds_stack_empty"
            | "ds_stack_push"
            | "ds_stack_pop"
            | "ds_stack_top" => {
                let stack = self.data.stack(integer(0))?;
                match name {
                    "ds_stack_clear" => {
                        stack.clear();
                        Undefined
                    }
                    "ds_stack_size" => Int(stack.len() as i32),
                    "ds_stack_empty" => Bool(stack.is_empty()),
                    "ds_stack_push" => {
                        stack.extend(args.into_iter().skip(1));
                        Undefined
                    }
                    "ds_stack_pop" => stack.pop().unwrap_or(Undefined),
                    _ => stack.last().cloned().unwrap_or(Undefined),
                }
            }
            "ds_queue_create" => Int(self
                .data
                .create(DataStructure::Queue(std::collections::VecDeque::new()))?),
            "ds_queue_copy" => {
                let src = self.data.queue(integer(1))?.clone();
                *self.data.queue(integer(0))? = src;
                Undefined
            }
            "ds_queue_clear"
            | "ds_queue_size"
            | "ds_queue_empty"
            | "ds_queue_enqueue"
            | "ds_queue_dequeue"
            | "ds_queue_head"
            | "ds_queue_tail" => {
                let queue = self.data.queue(integer(0))?;
                match name {
                    "ds_queue_clear" => {
                        queue.clear();
                        Undefined
                    }
                    "ds_queue_size" => Int(queue.len() as i32),
                    "ds_queue_empty" => Bool(queue.is_empty()),
                    "ds_queue_enqueue" => {
                        queue.extend(args.into_iter().skip(1));
                        Undefined
                    }
                    "ds_queue_dequeue" => queue.pop_front().unwrap_or(Undefined),
                    "ds_queue_head" => queue.front().cloned().unwrap_or(Undefined),
                    _ => queue.back().cloned().unwrap_or(Undefined),
                }
            }
            "struct_names_count" | "variable_struct_names_count" => match get(0) {
                Value::Struct(fields) => Int(fields.borrow().len() as i32),
                _ => Int(0),
            },
            "variable_instance_get_names" => {
                let receiver = self.resolve_receiver(&get(0), context)?;
                let names = match receiver {
                    Receiver::Instance(inst_id) => self
                        .world
                        .instances
                        .get(&inst_id)
                        .map(|inst| inst.vars.keys().cloned().map(Text).collect())
                        .unwrap_or_default(),
                    Receiver::Struct(fields) => fields.borrow().keys().cloned().map(Text).collect(),
                    Receiver::Global => self.globals.keys().cloned().map(Text).collect(),
                };
                Value::array(names)
            }
            "json_stringify" => Text(Arc::from(value_to_json(&get(0)).to_string())),
            "json_encode" => Text(Arc::from(self.data.map_to_json(integer(0))?.to_string())),
            "file_delete" => {
                if let Some(path) = self.world.file_path(&text(0)) {
                    let _ = crate::vfs::remove_file(path);
                }
                Bool(true)
            }
            "file_copy" => {
                if let (Some(src), Some(dst)) =
                    (self.world.read_path(&text(0)), self.world.file_path(&text(1)))
                {
                    let _ = crate::vfs::copy(src, dst);
                }
                Undefined
            }
            "file_rename" => {
                if let (Some(src), Some(dst)) =
                    (self.world.read_path(&text(0)), self.world.file_path(&text(1)))
                {
                    if src.starts_with(&self.world.save_root) {
                        let _ = crate::vfs::rename(src, dst);
                    } else {
                        let _ = crate::vfs::copy(src, dst);
                    }
                }
                Undefined
            }
            "directory_create" => {
                if let Some(path) = self.world.file_path(&text(0)) {
                    let _ = crate::vfs::create_dir_all(path);
                }
                Undefined
            }
            "directory_destroy" => {
                if let Some(path) = self.world.file_path(&text(0)) {
                    let _ = crate::vfs::remove_dir_all(path);
                }
                Undefined
            }
            "filename_path" => {
                let input = text(0);
                let path = std::path::Path::new(&input);
                let parent = path
                    .parent()
                    .and_then(std::path::Path::to_str)
                    .unwrap_or_default();
                Text(Arc::from(if parent.is_empty() {
                    String::new()
                } else {
                    format!("{parent}/")
                }))
            }
            "filename_change_ext" => {
                let input = text(0);
                let new_ext = text(1);
                let stem = match input.rfind('.') {
                    Some(dot) => &input[..dot],
                    None => &input,
                };
                Text(Arc::from(format!("{stem}{new_ext}")))
            }
            "keyboard_check_direct" => Bool(self.world.input.check(integer(0), 5)),
            "keyboard_clear" => {
                self.world.input.clear_key(integer(0));
                Undefined
            }
            "mouse_clear" => {
                self.world.input.clear_mouse(integer(0));
                Undefined
            }
            "io_clear" => {
                self.world.input.clear_all();
                Undefined
            }
            "mouse_check_button" => Bool(self.world.input.check_mouse(integer(0), 0)),
            "mouse_check_button_pressed" => Bool(self.world.input.check_mouse(integer(0), 1)),
            "mouse_check_button_released" => Bool(self.world.input.check_mouse(integer(0), -1)),
            "device_mouse_check_button" => Bool(self.world.input.check_mouse(integer(1), 0)),
            "device_mouse_check_button_pressed" => {
                Bool(self.world.input.check_mouse(integer(1), 1))
            }
            "device_mouse_check_button_released" => {
                Bool(self.world.input.check_mouse(integer(1), -1))
            }
            "mouse_wheel_up" => Bool(self.world.input.mouse_wheel > 0),
            "mouse_wheel_down" => Bool(self.world.input.mouse_wheel < 0),
            "audio_get_name" => Text(Arc::from(self.world.audio.name(integer(0)))),
            "audio_sound_is_playable" => Bool(self.world.audio.exists(integer(0))),
            "audio_group_name" => Text(Arc::from(self.world.audio.group_name(integer(0)))),
            "audio_group_get_assets" => Value::array(
                self.world
                    .audio
                    .group_assets(integer(0))
                    .into_iter()
                    .map(Int)
                    .collect(),
            ),
            "audio_group_load_progress" => Int(if self.world.audio.group_loaded(integer(0)) {
                100
            } else {
                0
            }),
            "audio_group_get_gain" => Real(self.world.audio.group_gain(integer(0))),
            "audio_group_stop_all" => {
                self.world.audio.stop_group(integer(0));
                Undefined
            }
            "audio_sound_loop" => {
                self.world.audio.set_loop(integer(0), yes(1));
                Undefined
            }
            "audio_sound_get_loop" => Bool(self.world.audio.get_loop(integer(0))),
            "audio_sound_loop_start" => {
                self.world.audio.set_loop_start(integer(0), num(1));
                Undefined
            }
            "audio_sound_get_loop_start" => Real(self.world.audio.get_loop_start(integer(0))),
            "audio_sound_loop_end" => {
                self.world.audio.set_loop_end(integer(0), num(1));
                Undefined
            }
            "audio_sound_get_loop_end" => Real(self.world.audio.get_loop_end(integer(0))),
            "audio_system_is_available"
            | "audio_system_is_initialised"
            | "audio_system_is_initialized" => Bool(true),
            "audio_group_set_gain" => {
                self.world
                    .audio
                    .set_group_gain(integer(0), num(1), num(2));
                Undefined
            }
            "audio_listener_position" => {
                self.world
                    .audio
                    .set_listener_position(num(0), num(1), num(2));
                Undefined
            }
            "audio_listener_orientation" => {
                self.world.audio.set_listener_orientation(
                    num(0),
                    num(1),
                    num(2),
                    num(3),
                    num(4),
                    num(5),
                );
                Undefined
            }
            "audio_falloff_set_model" => {
                self.world.audio.set_falloff_model(integer(0));
                Undefined
            }
            "audio_play_sound_at" => Int(self.world.audio.start(
                &self.world.root,
                &self.world.bundle_root,
                integer(0),
                crate::audio::PlaySound {
                    priority: num(8),
                    looping: yes(7),
                    gain: args.get(9).map(Value::real),
                    offset: args.get(10).map(Value::real),
                    pitch: args.get(11).map(Value::real),
                    emitter: None,
                    spatial: Some(([num(1), num(2), num(3)], num(4), num(5), num(6))),
                },
            )?),
            "os_is_paused" => Bool(false),
            "os_is_network_connected" => Bool(false),
            "os_powersave_enable" | "os_set_orientation_lock" | "url_open" => Undefined,
            "os_get_info" => Int(self.data.create(DataStructure::Map(DsMap::default()))?),
            "os_get_config" => Text(Arc::from("Default")),
            "environment_get_variable" => Text(Arc::from(
                std::env::var(text(0)).unwrap_or_default(),
            )),
            "game_restart" => {
                self.world.restart_requested = true;
                Undefined
            }
            "gamepad_set_vibration" => {
                self.world
                    .pads
                    .set_vibration(integer(0), num(1), num(2));
                Undefined
            }
            "gamepad_set_color" | "gamepad_set_colour" => {
                self.world
                    .pads
                    .set_color(integer(0), integer(1) as u32);
                Undefined
            }
            "show_message" | "debug_event" | "gc_collect" | "gc_enable"
            | "random_use_old_version" => Undefined,
            "gc_is_enabled" => Bool(true),
            "point_distance_3d" => {
                let dx = num(3) - num(0);
                let dy = num(4) - num(1);
                let dz = num(5) - num(2);
                Real((dx * dx + dy * dy + dz * dz).sqrt())
            }
            "dot_product" => Real(num(0) * num(2) + num(1) * num(3)),
            "dot_product_3d" => Real(num(0) * num(3) + num(1) * num(4) + num(2) * num(5)),
            "dot_product_normalised" | "dot_product_normalized" => {
                let (x1, y1, x2, y2) = (num(0), num(1), num(2), num(3));
                let l1 = x1.hypot(y1);
                let l2 = x2.hypot(y2);
                Real(if l1 > 0.0 && l2 > 0.0 {
                    (x1 * x2 + y1 * y2) / (l1 * l2)
                } else {
                    0.0
                })
            }
            "dot_product_3d_normalised" | "dot_product_3d_normalized" => {
                let (x1, y1, z1) = (num(0), num(1), num(2));
                let (x2, y2, z2) = (num(3), num(4), num(5));
                let l1 = (x1 * x1 + y1 * y1 + z1 * z1).sqrt();
                let l2 = (x2 * x2 + y2 * y2 + z2 * z2).sqrt();
                Real(if l1 > 0.0 && l2 > 0.0 {
                    (x1 * x2 + y1 * y2 + z1 * z2) / (l1 * l2)
                } else {
                    0.0
                })
            }
            "median" => {
                if args.is_empty() {
                    Real(0.0)
                } else {
                    let mut vals: Vec<f64> = args.iter().map(Value::real).collect();
                    vals.sort_by(f64::total_cmp);
                    Real(vals[vals.len() / 2])
                }
            }
            "is_ptr" | "is_vec3" | "is_vec4" | "is_matrix" => Bool(false),
            "ptr" => get(0),
            // === Date & Time Built-ins ===
            "date_current_datetime" => Real(current_gm_datetime()),
            "date_create_datetime" => Real(encode_gm_datetime(
                integer(0),
                integer(1),
                integer(2),
                integer(3),
                integer(4),
                integer(5),
            )),
            "date_valid_datetime" => {
                let (y, m, d, hh, mm, ss) = (
                    integer(0),
                    integer(1),
                    integer(2),
                    integer(3),
                    integer(4),
                    integer(5),
                );
                let valid = (1..=12).contains(&m)
                    && d >= 1
                    && d <= days_in_month(y, m)
                    && (0..24).contains(&hh)
                    && (0..60).contains(&mm)
                    && (0..60).contains(&ss);
                Bool(valid)
            }
            "date_get_year"
            | "date_get_month"
            | "date_get_day"
            | "date_get_hour"
            | "date_get_minute"
            | "date_get_second"
            | "date_get_weekday"
            | "date_get_day_of_year"
            | "date_get_week"
            | "date_get_hour_of_year"
            | "date_get_minute_of_year"
            | "date_get_second_of_year" => {
                let dt = num(0);
                let (y, m, d, hh, mm, ss, wday, doy) = decode_gm_datetime(dt);
                Int(match name {
                    "date_get_year" => y,
                    "date_get_month" => m,
                    "date_get_day" => d,
                    "date_get_hour" => hh,
                    "date_get_minute" => mm,
                    "date_get_second" => ss,
                    "date_get_weekday" => wday,
                    "date_get_day_of_year" => doy,
                    "date_get_week" => ((doy - 1) / 7) + 1,
                    "date_get_hour_of_year" => (doy - 1) * 24 + hh,
                    "date_get_minute_of_year" => ((doy - 1) * 24 + hh) * 60 + mm,
                    _ => (((doy - 1) * 24 + hh) * 60 + mm) * 60 + ss,
                })
            }
            "date_inc_second" => Real(num(0) + num(1) / 86_400.0),
            "date_inc_minute" => Real(num(0) + num(1) / 1_440.0),
            "date_inc_hour" => Real(num(0) + num(1) / 24.0),
            "date_inc_day" => Real(num(0) + num(1)),
            "date_inc_week" => Real(num(0) + num(1) * 7.0),
            "date_inc_month" => {
                let (y, m, d, hh, mm, ss, _, _) = decode_gm_datetime(num(0));
                let total_m = (y * 12 + (m - 1)) + integer(1);
                let ny = total_m.div_euclid(12);
                let nm = total_m.rem_euclid(12) + 1;
                let nd = d.min(days_in_month(ny, nm));
                Real(encode_gm_datetime(ny, nm, nd, hh, mm, ss))
            }
            "date_inc_year" => {
                let (y, m, d, hh, mm, ss, _, _) = decode_gm_datetime(num(0));
                let ny = y + integer(1);
                let nd = d.min(days_in_month(ny, m));
                Real(encode_gm_datetime(ny, m, nd, hh, mm, ss))
            }
            "date_second_span" => Real((num(1) - num(0)).abs() * 86_400.0),
            "date_minute_span" => Real((num(1) - num(0)).abs() * 1_440.0),
            "date_hour_span" => Real((num(1) - num(0)).abs() * 24.0),
            "date_day_span" => Real((num(1) - num(0)).abs()),
            "date_week_span" => Real((num(1) - num(0)).abs() / 7.0),
            "date_month_span" => Real((num(1) - num(0)).abs() / 30.4375),
            "date_year_span" => Real((num(1) - num(0)).abs() / 365.2425),
            "date_compare_datetime" => {
                let diff = num(0) - num(1);
                Int(if diff.abs() < 1e-6 { 0 } else if diff < 0.0 { -1 } else { 1 })
            }
            "date_compare_date" => {
                let a = num(0).floor();
                let b = num(1).floor();
                Int(if a < b { -1 } else if a > b { 1 } else { 0 })
            }
            "date_compare_time" => {
                let a = num(0).rem_euclid(1.0);
                let b = num(1).rem_euclid(1.0);
                Int(if (a - b).abs() < 1e-6 { 0 } else if a < b { -1 } else { 1 })
            }
            "date_date_of" => Real(num(0).floor()),
            "date_time_of" => Real(num(0).rem_euclid(1.0)),
            "date_is_today" => Bool(num(0).floor() == current_gm_datetime().floor()),
            "date_leap_year" => {
                let (y, _, _, _, _, _, _, _) = decode_gm_datetime(num(0));
                Bool(is_leap_year(y))
            }
            "date_days_in_month" => {
                let (y, m, _, _, _, _, _, _) = decode_gm_datetime(num(0));
                Int(days_in_month(y, m))
            }
            "date_days_in_year" => {
                let (y, _, _, _, _, _, _, _) = decode_gm_datetime(num(0));
                Int(if is_leap_year(y) { 366 } else { 365 })
            }
            "date_datetime_string" => {
                let (y, m, d, hh, mm, ss, _, _) = decode_gm_datetime(num(0));
                Text(Arc::from(format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}")))
            }
            "date_date_string" => {
                let (y, m, d, _, _, _, _, _) = decode_gm_datetime(num(0));
                Text(Arc::from(format!("{y:04}-{m:02}-{d:02}")))
            }
            "date_time_string" => {
                let (_, _, _, hh, mm, ss, _, _) = decode_gm_datetime(num(0));
                Text(Arc::from(format!("{hh:02}:{mm:02}:{ss:02}")))
            }
            "date_set_timezone" => Undefined,
            "date_get_timezone" => Int(0),

            // === Shader Replace Simple Extension (dev hot-reload hook) ===
            name if name.starts_with("shader_replace_simple") => {
                if name.ends_with("error") {
                    Text(Arc::from(""))
                } else if name.ends_with("available") {
                    Bool(false)
                } else {
                    Int(0)
                }
            }
            // === Video Playback Built-ins (Chapter 5 & GMS2022+) ===
            "video_open" => {
                let raw = text(0);
                let root = self.world.root.clone();
                let bundle = self.world.bundle_root.clone();
                let old_surf = (self.world.render.video.surface_id >= 0)
                    .then_some(self.world.render.video.surface_id);
                let res = self.world.render.video.open(
                    &root,
                    &bundle,
                    &raw,
                    #[cfg(not(target_arch = "wasm32"))]
                    self.world.audio.output(),
                );
                if let Some(id) = old_surf {
                    self.world.render.free_surface(id);
                }
                Int(res)
            }
            "video_close" => {
                if let Some(old_surf) = self.world.render.video.close() {
                    self.world.render.free_surface(old_surf);
                }
                Undefined
            }
            "video_draw" => {
                let status = self.world.render.video.draw_status();
                Value::array(vec![Int(status), Int(self.world.render.video.surface_id)])
            }
            "video_get_status" => Int(self.world.render.video.status),
            "video_get_format" => Int(0),
            "video_get_volume" => Real(self.world.render.video.volume),
            "video_set_volume" => {
                self.world.render.video.set_volume(num(0));
                Undefined
            }
            "video_pause" => {
                self.world.render.video.pause();
                Undefined
            }
            "video_resume" => {
                self.world.render.video.resume();
                Undefined
            }
            "video_enable_loop" => {
                self.world.render.video.set_looping(yes(0));
                Undefined
            }
            "video_is_looping" => Bool(self.world.render.video.looping),
            "video_get_position" => Real(self.world.render.video.position_ms),
            "video_get_duration" => Real(self.world.render.video.duration_ms),
            "video_seek_to" => {
                self.world.render.video.seek_to(num(0));
                Undefined
            }

            // === Particle System Built-ins ===
            "part_system_create" => {
                let id = self.world.render.next_part_system;
                self.world.render.next_part_system = id.saturating_add(1);
                self.world.render.part_systems.insert(id, ParticleSystem::default());
                Int(id)
            }
            "part_system_create_layer" => {
                let id = self.world.render.next_part_system;
                self.world.render.next_part_system = id.saturating_add(1);
                let mut sys = ParticleSystem {
                    persistent: yes(1),
                    ..ParticleSystem::default()
                };
                let selector = get(0);
                if let Some(layer) = self.world.layers.iter().find(|l| match &selector {
                    Text(name) => name == &l.name,
                    other => other.id() == l.id,
                }) {
                    sys.layer = layer.id;
                    sys.depth = layer.depth;
                }
                self.world.render.part_systems.insert(id, sys);
                Int(id)
            }
            "part_system_destroy" => {
                self.world.render.part_systems.remove(&integer(0));
                Undefined
            }
            "part_system_exists" => Bool(self.world.render.part_systems.contains_key(&integer(0))),
            "part_system_clear" | "part_particles_clear" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.particles.clear();
                }
                Undefined
            }
            "part_system_depth" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.depth = integer(1);
                }
                Undefined
            }
            "part_system_position" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.position = [num(1), num(2)];
                }
                Undefined
            }
            "part_system_automatic_update" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.auto_update = yes(1);
                }
                Undefined
            }
            "part_system_automatic_draw" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.auto_draw = yes(1);
                }
                Undefined
            }
            "part_system_get_layer" => Int(self
                .world
                .render
                .part_systems
                .get(&integer(0))
                .map(|s| s.layer)
                .unwrap_or(-1)),
            "part_system_layer" => {
                let sys_id = integer(0);
                let selector = get(1);
                let found = self
                    .world
                    .layers
                    .iter()
                    .find(|l| match &selector {
                        Text(name) => name == &l.name,
                        other => other.id() == l.id,
                    })
                    .map(|l| (l.id, l.depth));
                if let (Some(sys), Some((lid, ldepth))) =
                    (self.world.render.part_systems.get_mut(&sys_id), found)
                {
                    sys.layer = lid;
                    sys.depth = ldepth;
                }
                Undefined
            }
            "part_system_draw_order" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.old_to_new = yes(1);
                }
                Undefined
            }
            "part_system_update" => {
                self.update_particle_system(integer(0));
                Undefined
            }
            "part_system_drawit" => {
                self.draw_particle_system(integer(0));
                Undefined
            }
            "part_particles_count" => Int(self
                .world
                .render
                .part_systems
                .get(&integer(0))
                .map(|s| s.particles.len() as i32)
                .unwrap_or(0)),
            "part_particles_create"
            | "part_particles_create_color"
            | "part_particles_create_colour" => {
                let sys_id = integer(0);
                let (px, py) = (num(1), num(2));
                let kind = integer(3);
                let (color_override, count) = if name == "part_particles_create" {
                    (None, integer(4))
                } else {
                    (Some(integer(4) as u32 & 0x00ff_ffff), integer(5))
                };
                self.spawn_particles(sys_id, px, py, kind, count, color_override);
                Undefined
            }
            "part_particles_burst" => {
                let sys_id = integer(0);
                let (px, py) = (num(1), num(2));
                let kind = integer(3);
                let count = if args.len() > 4 { integer(4) } else { 1 };
                self.spawn_particles(sys_id, px, py, kind, count, None);
                Undefined
            }
            "part_type_create" => {
                let id = self.world.render.next_part_type;
                self.world.render.next_part_type = id.saturating_add(1);
                self.world.render.part_types.insert(id, ParticleType::default());
                Int(id)
            }
            "part_type_destroy" => {
                self.world.render.part_types.remove(&integer(0));
                Undefined
            }
            "part_type_exists" => Bool(self.world.render.part_types.contains_key(&integer(0))),
            "part_type_clear" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    *pt = ParticleType::default();
                }
                Undefined
            }
            "part_type_shape" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.sprite = -1;
                    pt.shape = integer(1);
                }
                Undefined
            }
            "part_type_sprite" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.sprite = integer(1);
                    pt.sprite_animate = yes(2);
                    pt.sprite_stretch = yes(3);
                    pt.sprite_random = yes(4);
                }
                Undefined
            }
            "part_type_subimage" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.sprite = integer(1);
                    pt.subimage = integer(2);
                    pt.sprite_animate = false;
                    pt.sprite_stretch = false;
                    pt.sprite_random = false;
                }
                Undefined
            }
            "part_type_size" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    let v = [num(1), num(2), num(3), num(4)];
                    pt.size_x = v;
                    pt.size_y = v;
                }
                Undefined
            }
            "part_type_size_x" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.size_x = [num(1), num(2), num(3), num(4)];
                }
                Undefined
            }
            "part_type_size_y" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.size_y = [num(1), num(2), num(3), num(4)];
                }
                Undefined
            }
            "part_type_scale" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.scale = [num(1), num(2)];
                }
                Undefined
            }
            "part_type_speed" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.speed = [num(1), num(2), num(3), num(4)];
                }
                Undefined
            }
            "part_type_direction" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.dir = [num(1), num(2), num(3), num(4)];
                }
                Undefined
            }
            "part_type_orientation" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.orient = [num(1), num(2), num(3), num(4)];
                    pt.orient_relative = yes(5);
                }
                Undefined
            }
            "part_type_gravity" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.gravity = num(1);
                    pt.gravity_dir = num(2);
                }
                Undefined
            }
            "part_type_life" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.life = [num(1), num(2)];
                }
                Undefined
            }
            "part_type_color1" | "part_type_colour1" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    let c = integer(1) as u32 & 0x00ff_ffff;
                    pt.color_mode = ParticleColorMode::Stops {
                        colors: [c, c, c],
                        count: 1,
                    };
                }
                Undefined
            }
            "part_type_color2" | "part_type_colour2" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    let c1 = integer(1) as u32 & 0x00ff_ffff;
                    let c2 = integer(2) as u32 & 0x00ff_ffff;
                    pt.color_mode = ParticleColorMode::Stops {
                        colors: [c1, c2, c2],
                        count: 2,
                    };
                }
                Undefined
            }
            "part_type_color3" | "part_type_colour3" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    let c1 = integer(1) as u32 & 0x00ff_ffff;
                    let c2 = integer(2) as u32 & 0x00ff_ffff;
                    let c3 = integer(3) as u32 & 0x00ff_ffff;
                    pt.color_mode = ParticleColorMode::Stops {
                        colors: [c1, c2, c3],
                        count: 3,
                    };
                }
                Undefined
            }
            "part_type_color_mix" | "part_type_colour_mix" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.color_mode = ParticleColorMode::Mix(
                        integer(1) as u32 & 0x00ff_ffff,
                        integer(2) as u32 & 0x00ff_ffff,
                    );
                }
                Undefined
            }
            "part_type_color_rgb" | "part_type_colour_rgb" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.color_mode = ParticleColorMode::Rgb([
                        integer(1).clamp(0, 255) as u8,
                        integer(2).clamp(0, 255) as u8,
                        integer(3).clamp(0, 255) as u8,
                        integer(4).clamp(0, 255) as u8,
                        integer(5).clamp(0, 255) as u8,
                        integer(6).clamp(0, 255) as u8,
                    ]);
                }
                Undefined
            }
            "part_type_color_hsv" | "part_type_colour_hsv" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.color_mode = ParticleColorMode::Hsv([
                        integer(1).clamp(0, 255) as u8,
                        integer(2).clamp(0, 255) as u8,
                        integer(3).clamp(0, 255) as u8,
                        integer(4).clamp(0, 255) as u8,
                        integer(5).clamp(0, 255) as u8,
                        integer(6).clamp(0, 255) as u8,
                    ]);
                }
                Undefined
            }
            "part_type_alpha1" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    let a = num(1).clamp(0.0, 1.0);
                    pt.alphas = [a, a, a];
                    pt.alpha_count = 1;
                }
                Undefined
            }
            "part_type_alpha2" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    let a1 = num(1).clamp(0.0, 1.0);
                    let a2 = num(2).clamp(0.0, 1.0);
                    pt.alphas = [a1, a2, a2];
                    pt.alpha_count = 2;
                }
                Undefined
            }
            "part_type_alpha3" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.alphas = [
                        num(1).clamp(0.0, 1.0),
                        num(2).clamp(0.0, 1.0),
                        num(3).clamp(0.0, 1.0),
                    ];
                    pt.alpha_count = 3;
                }
                Undefined
            }
            "part_type_blend" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.additive = yes(1);
                }
                Undefined
            }
            "part_type_step" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.step_count = integer(1);
                    pt.step_type = integer(2);
                }
                Undefined
            }
            "part_type_death" => {
                if let Some(pt) = self.world.render.part_types.get_mut(&integer(0)) {
                    pt.death_count = integer(1);
                    pt.death_type = integer(2);
                }
                Undefined
            }
            "part_emitter_create" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    let id = sys.next_emitter;
                    sys.next_emitter = id.saturating_add(1);
                    sys.emitters.insert(id, ParticleEmitter::default());
                    Int(id)
                } else {
                    Int(-1)
                }
            }
            "part_emitter_destroy" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.emitters.remove(&integer(1));
                }
                Undefined
            }
            "part_emitter_destroy_all" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    sys.emitters.clear();
                }
                Undefined
            }
            "part_emitter_exists" => Bool(
                self.world
                    .render
                    .part_systems
                    .get(&integer(0))
                    .is_some_and(|s| s.emitters.contains_key(&integer(1))),
            ),
            "part_emitter_clear" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    if let Some(em) = sys.emitters.get_mut(&integer(1)) {
                        *em = ParticleEmitter::default();
                    }
                }
                Undefined
            }
            "part_emitter_region" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    if let Some(em) = sys.emitters.get_mut(&integer(1)) {
                        em.rect = [num(2), num(3), num(4), num(5)];
                        em.shape = integer(6);
                        em.distr = integer(7);
                    }
                }
                Undefined
            }
            "part_emitter_stream" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    if let Some(em) = sys.emitters.get_mut(&integer(1)) {
                        em.stream_type = integer(2);
                        em.stream_count = integer(3);
                    }
                }
                Undefined
            }
            "part_emitter_burst" => {
                self.spawn_emitter_particles(integer(0), integer(1), integer(2), integer(3));
                Undefined
            }
            "part_emitter_enable" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    if let Some(em) = sys.emitters.get_mut(&integer(1)) {
                        em.enabled = yes(2);
                    }
                }
                Undefined
            }
            "part_emitter_delay" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    if let Some(em) = sys.emitters.get_mut(&integer(1)) {
                        let scale = if integer(4) == 0 { self.world.fps } else { 1.0 };
                        em.delay_min = num(2).max(0.0) * scale;
                        em.delay_max = num(3).max(0.0) * scale;
                        em.delay_left = em.delay_min;
                    }
                }
                Undefined
            }
            "part_emitter_interval" => {
                if let Some(sys) = self.world.render.part_systems.get_mut(&integer(0)) {
                    if let Some(em) = sys.emitters.get_mut(&integer(1)) {
                        let scale = if integer(4) == 0 { self.world.fps } else { 1.0 };
                        em.interval_min = num(2).max(0.0) * scale;
                        em.interval_max = num(3).max(0.0) * scale;
                        em.interval_left = 0.0;
                    }
                }
                Undefined
            }

            // === Path Built-ins ===
            "path_exists" => Bool(
                self.world
                    .assets
                    .paths
                    .get(integer(0) as usize)
                    .is_some_and(Option::is_some),
            ),
            "path_get_name" => self
                .world
                .assets
                .paths
                .get(integer(0) as usize)
                .and_then(Option::as_ref)
                .map(|p| Text(p.name.clone()))
                .unwrap_or_else(|| Text(Arc::from(""))),
            "path_get_number" => Int(self
                .world
                .assets
                .paths
                .get(integer(0) as usize)
                .and_then(Option::as_ref)
                .map(|p| p.points.len() as i32)
                .unwrap_or(0)),
            "path_get_length" => Real(self
                .world
                .assets
                .paths
                .get(integer(0) as usize)
                .and_then(Option::as_ref)
                .map(|p| p.length())
                .unwrap_or(0.0)),
            "path_get_x" | "path_get_y" => {
                let pt = self
                    .world
                    .assets
                    .paths
                    .get(integer(0) as usize)
                    .and_then(Option::as_ref)
                    .map(|p| p.sample(num(1)))
                    .unwrap_or([0.0, 0.0]);
                Real(pt[usize::from(name.ends_with('y'))])
            }
            "path_get_point_x" | "path_get_point_y" | "path_get_point_speed" => {
                let idx = match name {
                    "path_get_point_x" => 0,
                    "path_get_point_y" => 1,
                    _ => 2,
                };
                Real(self
                    .world
                    .assets
                    .paths
                    .get(integer(0) as usize)
                    .and_then(Option::as_ref)
                    .and_then(|p| p.points.get(integer(1) as usize))
                    .map(|pt| pt[idx])
                    .unwrap_or(0.0))
            }
            "path_get_closed" => Bool(self
                .world
                .assets
                .paths
                .get(integer(0) as usize)
                .and_then(Option::as_ref)
                .is_some_and(|p| p.closed)),
            "path_get_kind" => Int(self
                .world
                .assets
                .paths
                .get(integer(0) as usize)
                .and_then(Option::as_ref)
                .map(|p| i32::from(p.smooth))
                .unwrap_or(0)),
            "path_get_precision" => Int(self
                .world
                .assets
                .paths
                .get(integer(0) as usize)
                .and_then(Option::as_ref)
                .map(|p| p.precision)
                .unwrap_or(4)),
            "path_add" => {
                let idx = self.world.assets.paths.len() as i32;
                self.world.assets.paths.push(Some(crate::game::PathAsset {
                    name: Arc::from(format!("__path_{idx}")),
                    smooth: false,
                    closed: false,
                    precision: 4,
                    points: Vec::new(),
                }));
                Int(idx)
            }
            "path_delete" => {
                if let Some(slot) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    *slot = None;
                }
                Undefined
            }
            "path_add_point" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    p.points.push([num(1), num(2), num(3)]);
                }
                Undefined
            }
            "path_clear_points" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    p.points.clear();
                }
                Undefined
            }
            "path_set_closed" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    p.closed = yes(1);
                }
                Undefined
            }
            "path_set_kind" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    p.smooth = yes(1);
                }
                Undefined
            }
            "path_set_precision" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    p.precision = integer(1);
                }
                Undefined
            }
            "path_start" => {
                let path_id = integer(0);
                let speed = num(1);
                let endaction = integer(2);
                let absolute = yes(3);
                let pos = if speed < 0.0 { 1.0 } else { 0.0 };
                let p_start = self
                    .world
                    .assets
                    .paths
                    .get(path_id as usize)
                    .and_then(Option::as_ref)
                    .map(|p| p.sample(pos))
                    .unwrap_or([0.0, 0.0]);
                if let Some(inst) = id.and_then(|id| self.world.instances.get_mut(&id)) {
                    inst.path_index = path_id;
                    inst.path_speed = speed;
                    inst.path_position = pos;
                    inst.path_positionprevious = pos;
                    inst.path_endaction = endaction;
                    inst.path_anchor = p_start;
                    if absolute {
                        inst.path_origin = p_start;
                        inst.x = p_start[0];
                        inst.y = p_start[1];
                    } else {
                        inst.path_origin = [inst.x, inst.y];
                    }
                }
                Undefined
            }
            "path_end" => {
                if let Some(inst) = id.and_then(|id| self.world.instances.get_mut(&id)) {
                    inst.path_index = -1;
                    inst.path_speed = 0.0;
                }
                Undefined
            }
            "path_duplicate" => {
                let cloned = self
                    .world
                    .assets
                    .paths
                    .get(integer(0) as usize)
                    .and_then(Option::as_ref)
                    .cloned();
                if let Some(mut p) = cloned {
                    let idx = self.world.assets.paths.len() as i32;
                    p.name = Arc::from(format!("{}_dup_{idx}", p.name));
                    self.world.assets.paths.push(Some(p));
                    Int(idx)
                } else {
                    Int(-1)
                }
            }
            "path_assign" => {
                let src = self
                    .world
                    .assets
                    .paths
                    .get(integer(1) as usize)
                    .and_then(Option::as_ref)
                    .cloned();
                if let (Some(src), Some(Some(dst))) =
                    (src, self.world.assets.paths.get_mut(integer(0) as usize))
                {
                    dst.smooth = src.smooth;
                    dst.closed = src.closed;
                    dst.precision = src.precision;
                    dst.points = src.points;
                }
                Undefined
            }
            "path_append" => {
                let src_pts = self
                    .world
                    .assets
                    .paths
                    .get(integer(1) as usize)
                    .and_then(Option::as_ref)
                    .map(|p| p.points.clone());
                if let (Some(pts), Some(Some(dst))) =
                    (src_pts, self.world.assets.paths.get_mut(integer(0) as usize))
                {
                    dst.points.extend(pts);
                }
                Undefined
            }
            "path_insert_point" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    let idx = (integer(1).max(0) as usize).min(p.points.len());
                    p.points.insert(idx, [num(2), num(3), num(4)]);
                }
                Undefined
            }
            "path_change_point" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    let idx = integer(1) as usize;
                    if let Some(pt) = p.points.get_mut(idx) {
                        *pt = [num(2), num(3), num(4)];
                    }
                }
                Undefined
            }
            "path_delete_point" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    let idx = integer(1) as usize;
                    if idx < p.points.len() {
                        p.points.remove(idx);
                    }
                }
                Undefined
            }
            "path_reverse" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    p.points.reverse();
                }
                Undefined
            }
            "path_mirror" | "path_flip" => {
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    if !p.points.is_empty() {
                        let axis = usize::from(name == "path_flip");
                        let min = p.points.iter().map(|pt| pt[axis]).fold(f64::INFINITY, f64::min);
                        let max = p.points.iter().map(|pt| pt[axis]).fold(f64::NEG_INFINITY, f64::max);
                        let sum = min + max;
                        for pt in &mut p.points {
                            pt[axis] = sum - pt[axis];
                        }
                    }
                }
                Undefined
            }
            "path_shift" => {
                let (dx, dy) = (num(1), num(2));
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    for pt in &mut p.points {
                        pt[0] += dx;
                        pt[1] += dy;
                    }
                }
                Undefined
            }
            "path_scale" | "path_rescale" => {
                let (sx, sy) = (num(1), num(2));
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    if !p.points.is_empty() {
                        let cx = p.points.iter().map(|pt| pt[0]).sum::<f64>() / p.points.len() as f64;
                        let cy = p.points.iter().map(|pt| pt[1]).sum::<f64>() / p.points.len() as f64;
                        for pt in &mut p.points {
                            pt[0] = cx + (pt[0] - cx) * sx;
                            pt[1] = cy + (pt[1] - cy) * sy;
                        }
                    }
                }
                Undefined
            }
            "path_rotate" => {
                let (sin, cos) = (-num(1)).to_radians().sin_cos();
                if let Some(Some(p)) = self.world.assets.paths.get_mut(integer(0) as usize) {
                    if !p.points.is_empty() {
                        let cx = p.points.iter().map(|pt| pt[0]).sum::<f64>() / p.points.len() as f64;
                        let cy = p.points.iter().map(|pt| pt[1]).sum::<f64>() / p.points.len() as f64;
                        for pt in &mut p.points {
                            let dx = pt[0] - cx;
                            let dy = pt[1] - cy;
                            pt[0] = cx + dx * cos - dy * sin;
                            pt[1] = cy + dx * sin + dy * cos;
                        }
                    }
                }
                Undefined
            }

            // === Instance Deactivation, Activation, Copy, Change & Collision Lists ===
            "instance_deactivate_all" => {
                let notme = yes(0);
                let ids: Vec<i32> = self.world.order.clone();
                for inst_id in ids {
                    if !notme || Some(inst_id) != id {
                        self.world.deactivate_instance(inst_id);
                    }
                }
                Undefined
            }
            "instance_deactivate_object" => {
                let selector = selector_arg(0);
                for inst_id in self.world.select(selector) {
                    self.world.deactivate_instance(inst_id);
                }
                Undefined
            }
            "instance_deactivate_region" => {
                let (l, t, w, h) = (num(0), num(1), num(2), num(3));
                let inside = yes(4);
                let notme = yes(5);
                let rect = [l, t, l + w, t + h];
                let ids: Vec<i32> = self.world.order.clone();
                for inst_id in ids {
                    if notme && Some(inst_id) == id {
                        continue;
                    }
                    if let Some(inst) = self.world.instances.get(&inst_id) {
                        let in_rect = self
                            .world
                            .instance_bounds(inst, [inst.x, inst.y])
                            .map(|b| overlaps(rect, b))
                            .unwrap_or_else(|| {
                                inst.x >= rect[0]
                                    && inst.x <= rect[2]
                                    && inst.y >= rect[1]
                                    && inst.y <= rect[3]
                            });
                        if in_rect == inside {
                            self.world.deactivate_instance(inst_id);
                        }
                    }
                }
                Undefined
            }
            "instance_deactivate_layer" | "instance_activate_layer" => {
                let selector = get(0);
                let layer_info = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(lname) => lname.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .map(|layer| {
                        let list = match &layer.data {
                            LayerData::Instances(ids) => ids.clone(),
                            _ => Vec::new(),
                        };
                        (layer.id, list)
                    });
                if let Some((layer_id, mut ids)) = layer_info {
                    for (&inst_id, inst) in &self.world.instances {
                        if inst.layer == layer_id && !ids.contains(&inst_id) {
                            ids.push(inst_id);
                        }
                    }
                    if name == "instance_deactivate_layer" {
                        for inst_id in ids {
                            self.world.deactivate_instance(inst_id);
                        }
                    } else {
                        for inst_id in ids {
                            self.world.activate_instance(inst_id);
                        }
                    }
                }
                Undefined
            }
            "instance_activate_all" => {
                self.world.activate_all();
                Undefined
            }
            "instance_activate_object" => {
                let selector = selector_arg(0);
                let to_activate: Vec<i32> = self
                    .world
                    .deactivated
                    .iter()
                    .copied()
                    .filter(|&inst_id| {
                        selector == -3
                            || inst_id == selector
                            || self
                                .world
                                .instances
                                .get(&inst_id)
                                .is_some_and(|i| self.world.is_a(i.object, selector))
                    })
                    .collect();
                for inst_id in to_activate {
                    self.world.activate_instance(inst_id);
                }
                Undefined
            }
            "instance_activate_region" => {
                let (l, t, w, h) = (num(0), num(1), num(2), num(3));
                let inside = yes(4);
                let rect = [l, t, l + w, t + h];
                let to_activate: Vec<i32> = self
                    .world
                    .deactivated
                    .iter()
                    .copied()
                    .filter(|&inst_id| {
                        self.world.instances.get(&inst_id).is_some_and(|inst| {
                            let in_rect = self
                                .world
                                .instance_bounds(inst, [inst.x, inst.y])
                                .map(|b| overlaps(rect, b))
                                .unwrap_or_else(|| {
                                    inst.x >= rect[0]
                                        && inst.x <= rect[2]
                                        && inst.y >= rect[1]
                                        && inst.y <= rect[3]
                                });
                            in_rect == inside
                        })
                    })
                    .collect();
                for inst_id in to_activate {
                    self.world.activate_instance(inst_id);
                }
                Undefined
            }
            "instance_change" => {
                if let Some(inst_id) = id {
                    let new_obj = integer(0);
                    let perf = yes(1);
                    if perf {
                        self.dispatch(inst_id, inst_id, 1, 0, depth)?;
                    }
                    self.world.change_instance_object(inst_id, new_obj);
                    if perf {
                        self.dispatch(inst_id, inst_id, 0, 0, depth)?;
                    }
                }
                Undefined
            }
            "instance_copy" => {
                if let Some(inst_id) = id {
                    Int(self.copy_instance(inst_id, yes(0), depth)?)
                } else {
                    Int(-4)
                }
            }
            "distance_to_object" => {
                let mut best = f64::INFINITY;
                if let Some(my_id) = id {
                    if let Some([l1, t1, r1, b1]) = self.world.instances.get(&my_id).map(|i| {
                        self.world
                            .instance_bounds(i, [i.x, i.y])
                            .unwrap_or([i.x, i.y, i.x, i.y])
                    }) {
                        for other_id in self.world.select(selector_arg(0)) {
                            if other_id == my_id {
                                continue;
                            }
                            if let Some(o) = self.world.instances.get(&other_id) {
                                let [l2, t2, r2, b2] = self
                                    .world
                                    .instance_bounds(o, [o.x, o.y])
                                    .unwrap_or([o.x, o.y, o.x, o.y]);
                                let dx = (l1 - r2).max(0.0).max(l2 - r1);
                                let dy = (t1 - b2).max(0.0).max(t2 - b1);
                                best = best.min(dx.hypot(dy));
                            }
                        }
                    }
                }
                Real(if best.is_finite() { best } else { 1_000_000_000.0 })
            }
            "collision_rectangle_list"
            | "collision_point_list"
            | "collision_circle_list"
            | "collision_ellipse_list"
            | "collision_line_list"
            | "instance_place_list"
            | "instance_position_list" => {
                let (mut hits, center, list_arg, ordered_arg) = match name {
                    "instance_place_list" => {
                        let selector = selector_arg(2);
                        let hits = id
                            .map(|i| {
                                self.world
                                    .instance_collision_list(i, [num(0), num(1)], selector, false)
                            })
                            .unwrap_or_default();
                        (hits, [num(0), num(1)], 3, 4)
                    }
                    "instance_position_list" => {
                        let selector = selector_arg(2);
                        let hits = self.world.collision_shape_list(
                            CollisionShape::Point([num(0), num(1)]),
                            selector,
                            None,
                            true,
                        );
                        (hits, [num(0), num(1)], 3, 4)
                    }
                    _ => {
                        let (shape, center, selector, prec_arg, exclude_arg, list_arg, ordered_arg) =
                            match name {
                                "collision_rectangle_list" => {
                                    let (l, t, r, b) = (
                                        num(0).min(num(2)),
                                        num(1).min(num(3)),
                                        num(0).max(num(2)) + 1.0,
                                        num(1).max(num(3)) + 1.0,
                                    );
                                    (
                                        CollisionShape::Rect([l, t, r, b]),
                                        [(l + r) * 0.5, (t + b) * 0.5],
                                        selector_arg(4),
                                        5,
                                        6,
                                        7,
                                        8,
                                    )
                                }
                                "collision_ellipse_list" => {
                                    let (l, t, r, b) = (
                                        num(0).min(num(2)),
                                        num(1).min(num(3)),
                                        num(0).max(num(2)) + 1.0,
                                        num(1).max(num(3)) + 1.0,
                                    );
                                    (
                                        CollisionShape::Ellipse([l, t, r, b]),
                                        [(l + r) * 0.5, (t + b) * 0.5],
                                        selector_arg(4),
                                        5,
                                        6,
                                        7,
                                        8,
                                    )
                                }
                                "collision_line_list" => (
                                    CollisionShape::Line([num(0), num(1)], [num(2), num(3)]),
                                    [num(0), num(1)],
                                    selector_arg(4),
                                    5,
                                    6,
                                    7,
                                    8,
                                ),
                                "collision_circle_list" => (
                                    CollisionShape::Circle([num(0), num(1)], num(2).abs()),
                                    [num(0), num(1)],
                                    selector_arg(3),
                                    4,
                                    5,
                                    6,
                                    7,
                                ),
                                _ => (
                                    CollisionShape::Point([num(0), num(1)]),
                                    [num(0), num(1)],
                                    selector_arg(2),
                                    3,
                                    4,
                                    5,
                                    6,
                                ),
                            };
                        let precise = yes(prec_arg);
                        let exclude = if yes(exclude_arg) { id } else { None };
                        let hits = self
                            .world
                            .collision_shape_list(shape, selector, exclude, precise);
                        (hits, center, list_arg, ordered_arg)
                    }
                };
                if yes(ordered_arg) && hits.len() > 1 {
                    hits.sort_by(|a, b| {
                        let da = self
                            .world
                            .instances
                            .get(a)
                            .map(|i| (i.x - center[0]).powi(2) + (i.y - center[1]).powi(2))
                            .unwrap_or(f64::INFINITY);
                        let db = self
                            .world
                            .instances
                            .get(b)
                            .map(|i| (i.x - center[0]).powi(2) + (i.y - center[1]).powi(2))
                            .unwrap_or(f64::INFINITY);
                        da.total_cmp(&db)
                    });
                }
                let count = hits.len() as i32;
                if let Ok(list) = self.data.list(integer(list_arg)) {
                    list.items.extend(hits.into_iter().map(Int));
                }
                Int(count)
            }

            // === GML 2.3+ / 2022+ Struct, Array, Hash, Callable, WeakRef, Asset, Buffer, Audio ===
            "asset_get_type" => Int(self
                .world
                .assets
                .asset_types
                .get(text(0).as_str())
                .copied()
                .unwrap_or(-1)),
            "asset_get_ids" => {
                let kind = integer(0);
                let mut ids: Vec<i32> = self
                    .world
                    .assets
                    .asset_types
                    .iter()
                    .filter(|(_, k)| **k == kind)
                    .filter_map(|(n, _)| self.world.assets.names.get(n).copied())
                    .collect();
                ids.sort_unstable();
                Value::array(ids.into_iter().map(Int).collect())
            }
            "array_foreach" => {
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    for (idx, val) in snapshot.into_iter().enumerate() {
                        self.call_value(
                            func.clone(),
                            context.this.value(),
                            context,
                            vec![val, Int(idx as i32)],
                            depth + 1,
                        )?;
                    }
                }
                Undefined
            }
            "array_map" => {
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    let mut out = Vec::with_capacity(snapshot.len());
                    for (idx, val) in snapshot.into_iter().enumerate() {
                        out.push(self.call_value(
                            func.clone(),
                            context.this.value(),
                            context,
                            vec![val, Int(idx as i32)],
                            depth + 1,
                        )?);
                    }
                    Value::array(out)
                } else {
                    Value::array(Vec::new())
                }
            }
            "array_filter" => {
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    let mut out = Vec::new();
                    for (idx, val) in snapshot.into_iter().enumerate() {
                        if self
                            .call_value(
                                func.clone(),
                                context.this.value(),
                                context,
                                vec![val.clone(), Int(idx as i32)],
                                depth + 1,
                            )?
                            .truth()
                        {
                            out.push(val);
                        }
                    }
                    Value::array(out)
                } else {
                    Value::array(Vec::new())
                }
            }
            "array_find_index" => {
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    let mut found = -1;
                    for (idx, val) in snapshot.into_iter().enumerate() {
                        if self
                            .call_value(
                                func.clone(),
                                context.this.value(),
                                context,
                                vec![val, Int(idx as i32)],
                                depth + 1,
                            )?
                            .truth()
                        {
                            found = idx as i32;
                            break;
                        }
                    }
                    Int(found)
                } else {
                    Int(-1)
                }
            }
            "array_any" | "array_all" => {
                let require_all = name == "array_all";
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    let mut res = require_all;
                    for (idx, val) in snapshot.into_iter().enumerate() {
                        let ok = self
                            .call_value(
                                func.clone(),
                                context.this.value(),
                                context,
                                vec![val, Int(idx as i32)],
                                depth + 1,
                            )?
                            .truth();
                        if require_all && !ok {
                            res = false;
                            break;
                        }
                        if !require_all && ok {
                            res = true;
                            break;
                        }
                    }
                    Bool(res)
                } else {
                    Bool(require_all)
                }
            }
            "array_sort" => {
                if let Array(items) = get(0) {
                    let cmp_arg = get(1);
                    if matches!(cmp_arg, Value::Function(_) | Value::Method(_)) {
                        let mut snapshot = items.borrow().clone();
                        self.merge_sort_gml(&mut snapshot, &cmp_arg, context, depth + 1)?;
                        *items.borrow_mut() = snapshot;
                    } else {
                        let asc = args.len() < 2 || yes(1);
                        items.borrow_mut().sort_by(|a, b| {
                            let ord = a.gml_cmp(b);
                            if asc { ord } else { ord.reverse() }
                        });
                    }
                }
                Undefined
            }
            "array_reduce" => {
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    let mut iter = snapshot.into_iter().enumerate();
                    let mut acc = if args.len() > 2 {
                        get(2)
                    } else {
                        iter.next().map(|(_, v)| v).unwrap_or(Undefined)
                    };
                    for (idx, val) in iter {
                        acc = self.call_value(
                            func.clone(),
                            context.this.value(),
                            context,
                            vec![acc, val, Int(idx as i32)],
                            depth + 1,
                        )?;
                    }
                    acc
                } else {
                    Undefined
                }
            }
            "array_map_ext" => {
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    let mut out = Vec::with_capacity(snapshot.len());
                    for (idx, val) in snapshot.into_iter().enumerate() {
                        out.push(self.call_value(
                            func.clone(),
                            context.this.value(),
                            context,
                            vec![val, Int(idx as i32)],
                            depth + 1,
                        )?);
                    }
                    let len = out.len() as i32;
                    *items.borrow_mut() = out;
                    Int(len)
                } else {
                    Int(0)
                }
            }
            "array_filter_ext" => {
                if let Array(items) = get(0) {
                    let func = get(1);
                    let snapshot = items.borrow().clone();
                    let mut out = Vec::new();
                    for (idx, val) in snapshot.into_iter().enumerate() {
                        if self
                            .call_value(
                                func.clone(),
                                context.this.value(),
                                context,
                                vec![val.clone(), Int(idx as i32)],
                                depth + 1,
                            )?
                            .truth()
                        {
                            out.push(val);
                        }
                    }
                    let len = out.len() as i32;
                    *items.borrow_mut() = out;
                    Int(len)
                } else {
                    Int(0)
                }
            }
            "array_reverse_ext" => {
                if let Array(items) = get(0) {
                    let mut items = items.borrow_mut();
                    items.reverse();
                    Int(items.len() as i32)
                } else {
                    Int(0)
                }
            }
            "array_shuffle" => {
                if let Array(items) = get(0) {
                    let mut out = items.borrow().clone();
                    for i in (1..out.len()).rev() {
                        let j = self.rng.next() as usize % (i + 1);
                        out.swap(i, j);
                    }
                    Value::array(out)
                } else {
                    Value::array(Vec::new())
                }
            }
            "array_shuffle_ext" => {
                if let Array(items) = get(0) {
                    let mut items = items.borrow_mut();
                    for i in (1..items.len()).rev() {
                        let j = self.rng.next() as usize % (i + 1);
                        items.swap(i, j);
                    }
                }
                Undefined
            }
            "array_unique" => {
                if let Array(items) = get(0) {
                    let mut out: Vec<Value> = Vec::new();
                    for val in items.borrow().iter() {
                        if !out.iter().any(|existing| existing.equal(val, self.epsilon)) {
                            out.push(val.clone());
                        }
                    }
                    Value::array(out)
                } else {
                    Value::array(Vec::new())
                }
            }
            "array_unique_ext" => {
                if let Array(items) = get(0) {
                    let mut out: Vec<Value> = Vec::new();
                    for val in items.borrow().iter() {
                        if !out.iter().any(|existing| existing.equal(val, self.epsilon)) {
                            out.push(val.clone());
                        }
                    }
                    let len = out.len() as i32;
                    *items.borrow_mut() = out;
                    Int(len)
                } else {
                    Int(0)
                }
            }
            "array_union" => {
                let mut out: Vec<Value> = Vec::new();
                for arg in args {
                    if let Array(items) = arg {
                        for val in items.borrow().iter() {
                            if !out.iter().any(|e| e.equal(val, self.epsilon)) {
                                out.push(val.clone());
                            }
                        }
                    }
                }
                Value::array(out)
            }
            "array_intersection" => {
                let mut arrays = Vec::new();
                for arg in args {
                    if let Array(items) = arg {
                        arrays.push(items.borrow().clone());
                    }
                }
                let mut out: Vec<Value> = Vec::new();
                if let Some((first, rest)) = arrays.split_first() {
                    for val in first {
                        if !out.iter().any(|e| e.equal(val, self.epsilon))
                            && rest
                                .iter()
                                .all(|other| other.iter().any(|x| x.equal(val, self.epsilon)))
                        {
                            out.push(val.clone());
                        }
                    }
                }
                Value::array(out)
            }
            "array_contains_ext" => {
                if let (Array(hay), Array(needles)) = (get(0), get(1)) {
                    let match_all = yes(2);
                    let hay = hay.borrow();
                    let needles = needles.borrow();
                    let ok = if match_all {
                        needles
                            .iter()
                            .all(|n| hay.iter().any(|v| v.equal(n, self.epsilon)))
                    } else {
                        needles
                            .iter()
                            .any(|n| hay.iter().any(|v| v.equal(n, self.epsilon)))
                    };
                    Bool(ok)
                } else {
                    Bool(false)
                }
            }
            "array_create_ext" => {
                let size = usize::try_from(integer(0))
                    .ok()
                    .filter(|n| *n <= ARRAY_LIMIT)
                    .ok_or_else(|| Error::new("invalid array length"))?;
                let func = get(1);
                let mut out = Vec::with_capacity(size);
                for idx in 0..size {
                    out.push(self.call_value(
                        func.clone(),
                        context.this.value(),
                        context,
                        vec![Int(idx as i32)],
                        depth + 1,
                    )?);
                }
                Value::array(out)
            }
            "variable_get_hash" => Text(Arc::from(text(0))),
            "struct_get_from_hash" => {
                let receiver = self.resolve_receiver(&get(0), context)?;
                self.get_member(&receiver, &text(1)).unwrap_or_default()
            }
            "struct_set_from_hash" => {
                let receiver = self.resolve_receiver(&get(0), context)?;
                self.set_member(&receiver, Arc::from(text(1)), get(2))?;
                Undefined
            }
            "struct_foreach" => {
                if let Value::Struct(fields) = get(0) {
                    let func = get(1);
                    let pairs: Vec<(Arc<str>, Value)> =
                        fields.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    for (k, v) in pairs {
                        self.call_value(
                            func.clone(),
                            context.this.value(),
                            context,
                            vec![Text(k), v],
                            depth + 1,
                        )?;
                    }
                }
                Undefined
            }
            "variable_clone" => deep_clone_value(&get(0)),
            "is_callable" => Bool(matches!(
                get(0),
                Value::Function(_) | Value::Method(_) | Value::Builtin(_)
            )),
            "method_call" => {
                let func = get(0);
                let call_args = match get(1) {
                    Array(items) => items.borrow().clone(),
                    _ => Vec::new(),
                };
                self.call_value(func, context.this.value(), context, call_args, depth + 1)?
            }
            "instanceof" => match get(0) {
                Value::Struct(s) => {
                    let borrowed = s.borrow();
                    let name = borrowed
                        .constructor
                        .clone()
                        .or_else(|| {
                            borrowed
                                .proto
                                .as_ref()
                                .and_then(|p| p.borrow().constructor.clone())
                        })
                        .unwrap_or_else(|| Arc::from("struct"));
                    Text(name)
                }
                _ => Undefined,
            },
            "is_instanceof" => match get(0) {
                Value::Struct(s) => {
                    let ctor = get(1);
                    let target_code = match &ctor {
                        Value::Function(c) => Some(*c),
                        Value::Method(m) => match m.target {
                            Callable::Code(c) => Some(c),
                            Callable::Builtin(_) => None,
                        },
                        other => self.script_code(other.id()).ok(),
                    };
                    if let Some(code) = target_code {
                        let target_static = self.get_or_create_static(code);
                        let mut cur = s.borrow().proto.clone();
                        let mut matched = false;
                        for _ in 0..32 {
                            let Some(proto) = cur else { break };
                            if Rc::ptr_eq(&proto, &target_static) {
                                matched = true;
                                break;
                            }
                            cur = proto.borrow().proto.clone();
                        }
                        Bool(matched)
                    } else {
                        Bool(false)
                    }
                }
                _ => Bool(false),
            },
            "static_get" => match get(0) {
                Value::Function(code) => Value::Struct(self.get_or_create_static(code)),
                Value::Method(m) => match m.target {
                    Callable::Code(c) => Value::Struct(self.get_or_create_static(c)),
                    Callable::Builtin(_) => Undefined,
                },
                Value::Struct(s) => s
                    .borrow()
                    .proto
                    .clone()
                    .map(Value::Struct)
                    .unwrap_or(Undefined),
                other => self
                    .script_code(other.id())
                    .ok()
                    .map(|c| Value::Struct(self.get_or_create_static(c)))
                    .unwrap_or(Undefined),
            },
            "static_set" => {
                if let (Value::Struct(target), Value::Struct(proto)) = (get(0), get(1)) {
                    target.borrow_mut().proto = Some(proto);
                }
                Undefined
            }
            "weak_ref_create" => {
                let mut map = Variables::default();
                map.insert(Arc::from("ref"), get(0));
                Value::object(map)
            }
            "weak_ref_alive" => match get(0) {
                Value::Struct(fields) => Bool(fields.borrow().contains_key("ref")),
                _ => Bool(false),
            },
            "weak_ref_any_alive" => Bool(true),

            // === Buffer, Surface, TextureGroup, Sprite/Tileset/Font Info ===
            "buffer_sizeof" => Int(match integer(0) {
                1 | 2 | 10 => 1,
                3 | 4 | 7 => 2,
                5 | 6 | 8 => 4,
                9 | 12 => 8,
                _ => 1,
            }),
            "buffer_resize" => {
                let new_size = integer(1).max(0) as usize;
                let buf = self.buffers.get(integer(0))?;
                buf.bytes.resize(new_size, 0);
                Undefined
            }
            "buffer_fill" => {
                let off = integer(1).max(0) as usize;
                let kind = integer(2);
                let val = get(3);
                let size = integer(4).max(0) as usize;
                self.buffers.get(integer(0))?.fill(off, kind, &val, size)?;
                Undefined
            }
            "buffer_get_type" => Int(self.buffers.get(integer(0))?.mode),
            "buffer_get_alignment" => Int(self.buffers.get(integer(0))?.alignment as i32),
            "base64_encode" => Text(Arc::from(b64_encode(text(0).as_bytes()))),
            "base64_decode" => Text(Arc::from(
                String::from_utf8_lossy(&b64_decode(&text(0))).into_owned(),
            )),
            "buffer_base64_encode" => {
                let off = integer(1).max(0) as usize;
                let size = integer(2).max(0) as usize;
                let buf = self.buffers.get(integer(0))?;
                let end = (off + size).min(buf.bytes.len());
                let slice = if off <= end { &buf.bytes[off..end] } else { &[] };
                Text(Arc::from(b64_encode(slice)))
            }
            "buffer_base64_decode" => {
                let bytes = b64_decode(&text(0));
                Int(self.buffers.loaded(bytes)?)
            }
            "buffer_base64_decode_ext" => {
                let bytes = b64_decode(&text(1));
                let off = integer(2).max(0) as usize;
                let _ = self.buffers.get(integer(0))?.copy_in(off, &bytes);
                Undefined
            }
            "buffer_crc32" => {
                let off = integer(1).max(0) as usize;
                let size = integer(2).max(0) as usize;
                let buf = self.buffers.get(integer(0))?;
                let end = (off + size).min(buf.bytes.len());
                let slice = if off <= end { &buf.bytes[off..end] } else { &[] };
                Long(i64::from(crc32_ieee(slice)))
            }
            "buffer_md5" => {
                let off = integer(1).max(0) as usize;
                let size = integer(2).max(0) as usize;
                let buf = self.buffers.get(integer(0))?;
                let end = (off + size).min(buf.bytes.len());
                let slice = if off <= end { &buf.bytes[off..end] } else { &[] };
                Text(Arc::from(md5_hex(slice)))
            }
            "md5_string_utf8" | "md5_string_unicode" => {
                Text(Arc::from(md5_hex(text(0).as_bytes())))
            }
            "md5_file" => {
                let digest = self
                    .world
                    .read_path(&text(0))
                    .and_then(|p| crate::vfs::read(p).ok())
                    .map(|bytes| md5_hex(&bytes))
                    .unwrap_or_default();
                Text(Arc::from(digest))
            }
            "buffer_sha1" => {
                let off = integer(1).max(0) as usize;
                let size = integer(2).max(0) as usize;
                let buf = self.buffers.get(integer(0))?;
                let end = (off + size).min(buf.bytes.len());
                let slice = if off <= end { &buf.bytes[off..end] } else { &[] };
                Text(Arc::from(sha1_hex(slice)))
            }
            "sha1_string_utf8" | "sha1_string_unicode" => {
                Text(Arc::from(sha1_hex(text(0).as_bytes())))
            }
            "sha1_file" => {
                let digest = self
                    .world
                    .read_path(&text(0))
                    .and_then(|p| crate::vfs::read(p).ok())
                    .map(|bytes| sha1_hex(&bytes))
                    .unwrap_or_default();
                Text(Arc::from(digest))
            }
            "buffer_get_surface" => {
                let buf_id = integer(0);
                let surf_id = integer(1);
                let off = if args.len() >= 4 {
                    integer(3).max(0) as usize
                } else {
                    integer(2).max(0) as usize
                };
                if let Some(pixels) = self.world.surface(surf_id).map(|s| s.pixels().to_vec()) {
                    let _ = self.buffers.get(buf_id)?.copy_in(off, &pixels);
                }
                Undefined
            }
            "buffer_set_surface" => {
                let buf_id = integer(0);
                let surf_id = integer(1);
                let off = if args.len() >= 4 {
                    integer(3).max(0) as usize
                } else {
                    integer(2).max(0) as usize
                };
                let src_bytes = self.buffers.get(buf_id)?.bytes.clone();
                if let Some(surface) = self.world.surface_mut(surf_id) {
                    let dst = surface.pixels_mut();
                    if off < src_bytes.len() {
                        let copy_len = dst.len().min(src_bytes.len() - off);
                        dst[..copy_len].copy_from_slice(&src_bytes[off..off + copy_len]);
                    }
                }
                Undefined
            }
            "buffer_load_partial" => {
                if let Some(path) = self.world.read_path(&text(1)) {
                    if let Ok(data) = crate::vfs::read(path) {
                        let src_off = integer(2).max(0) as usize;
                        let src_len = integer(3).max(0) as usize;
                        let dst_off = integer(4).max(0) as usize;
                        let end = src_off.saturating_add(src_len).min(data.len());
                        if src_off <= end {
                            let _ = self.buffers.get(integer(0))?.copy_in(dst_off, &data[src_off..end]);
                        }
                    }
                }
                Undefined
            }
            "buffer_async_group_begin" | "buffer_async_group_option" => Undefined,
            "buffer_async_group_end" => Int(1),
            "buffer_load_async" => {
                let buf_id = integer(0);
                let off = integer(2).max(0) as usize;
                let size = integer(3);
                if let Some(path) = self.world.read_path(&text(1)) {
                    if let Ok(data) = crate::vfs::read(path) {
                        let slice = if size > 0 {
                            &data[..data.len().min(size as usize)]
                        } else {
                            &data
                        };
                        let _ = self.buffers.get(buf_id)?.copy_in(off, slice);
                        return Ok(Int(1));
                    }
                }
                Int(-1)
            }
            "buffer_save_async" => {
                let buf_id = integer(0);
                let off = integer(2).max(0) as usize;
                let size = integer(3).max(0) as usize;
                if let Some(path) = self.world.file_path(&text(1)) {
                    let buf = self.buffers.get(buf_id)?;
                    let end = off.saturating_add(size).min(buf.bytes.len());
                    if off <= end {
                        let _ = crate::vfs::write(path, &buf.bytes[off..end]);
                    }
                }
                Int(1)
            }
            "buffer_save_ext" => {
                if let Some(path) = self.world.file_path(&text(1)) {
                    let off = integer(2).max(0) as usize;
                    let size = integer(3).max(0) as usize;
                    let buf = self.buffers.get(integer(0))?;
                    let end = (off + size).min(buf.bytes.len());
                    if off <= end {
                        let _ = crate::vfs::write(path, &buf.bytes[off..end]);
                    }
                }
                Undefined
            }
            "buffer_load_ext" => {
                if let Some(path) = self.world.read_path(&text(1)) {
                    if let Ok(data) = crate::vfs::read(path) {
                        let off = integer(2).max(0) as usize;
                        let _ = self.buffers.get(integer(0))?.copy_in(off, &data);
                    }
                }
                Undefined
            }
            "surface_depth_disable" => {
                self.world.render.surface_depth_disabled = yes(0);
                Undefined
            }
            "surface_get_depth_disable" => Bool(self.world.render.surface_depth_disabled),
            "surface_get_format" => Int(0),
            "surface_format_is_supported" => Bool(integer(0) == 0),
            "texturegroup_load" | "texturegroup_unload" | "texturegroup_set_mode"
            | "texture_global_scale" => Undefined,
            "texturegroup_get_status" => Int(2), // texturegroup_status_loaded
            "sprite_get_info" => {
                let spr_id = integer(0);
                let mut map = Variables::default();
                let info = self.world.assets.graphics.sprite(spr_id).map(|spr| {
                    let dyn_dims: Option<Vec<(u32, u32)>> = self
                        .world
                        .assets
                        .graphics
                        .dynamic_sprite_frames(spr_id)
                        .map(|frames| frames.iter().map(|c| c.dimensions()).collect());
                    let page_frames: Vec<(usize, [f64; 4], [f64; 4])> = spr
                        .frames
                        .iter()
                        .map(|&ptr| {
                            let (src, tgt) = self
                                .world
                                .assets
                                .graphics
                                .page_item(ptr)
                                .map(|p| (p.source, p.target))
                                .unwrap_or((
                                    [0.0, 0.0, f64::from(spr.size[0]), f64::from(spr.size[1])],
                                    [0.0, 0.0, f64::from(spr.size[0]), f64::from(spr.size[1])],
                                ));
                            (ptr, src, tgt)
                        })
                        .collect();
                    (
                        spr.size,
                        spr.bounds,
                        spr.origin,
                        spr.speed,
                        spr.name.clone(),
                        dyn_dims,
                        page_frames,
                    )
                });
                if let Some((size, bounds, origin, speed, spr_name, dyn_dims, page_frames)) = info {
                    let frames_vec: Vec<Value> = if let Some(dyn_dims) = dyn_dims {
                        let tex_id = self
                            .world
                            .render
                            .register_texture(TextureRef::DynamicSprite(spr_id))
                            .unwrap_or(-1);
                        dyn_dims
                            .into_iter()
                            .map(|(w, h)| {
                                let mut fm = Variables::default();
                                fm.insert(Arc::from("x"), Int(0));
                                fm.insert(Arc::from("y"), Int(0));
                                fm.insert(Arc::from("w"), Int(w as i32));
                                fm.insert(Arc::from("h"), Int(h as i32));
                                fm.insert(Arc::from("x_offset"), Int(0));
                                fm.insert(Arc::from("y_offset"), Int(0));
                                fm.insert(Arc::from("crop_width"), Int(w as i32));
                                fm.insert(Arc::from("crop_height"), Int(h as i32));
                                fm.insert(Arc::from("original_width"), Int(size[0] as i32));
                                fm.insert(Arc::from("original_height"), Int(size[1] as i32));
                                fm.insert(Arc::from("texture"), Int(tex_id));
                                Value::object(fm)
                            })
                            .collect()
                    } else {
                        page_frames
                            .into_iter()
                            .map(|(ptr, src, tgt)| {
                                let tex_id = if ptr != 0 {
                                    self.world
                                        .render
                                        .register_texture(TextureRef::PageItem(ptr))
                                        .unwrap_or(-1)
                                } else {
                                    -1
                                };
                                let mut fm = Variables::default();
                                fm.insert(Arc::from("x"), Real(src[0]));
                                fm.insert(Arc::from("y"), Real(src[1]));
                                fm.insert(Arc::from("w"), Real(src[2]));
                                fm.insert(Arc::from("h"), Real(src[3]));
                                fm.insert(Arc::from("x_offset"), Real(tgt[0]));
                                fm.insert(Arc::from("y_offset"), Real(tgt[1]));
                                fm.insert(Arc::from("crop_width"), Real(tgt[2]));
                                fm.insert(Arc::from("crop_height"), Real(tgt[3]));
                                fm.insert(Arc::from("original_width"), Int(size[0] as i32));
                                fm.insert(Arc::from("original_height"), Int(size[1] as i32));
                                fm.insert(Arc::from("texture"), Int(tex_id));
                                Value::object(fm)
                            })
                            .collect()
                    };
                    let num_subimages = frames_vec.len() as i32;
                    map.insert(Arc::from("width"), Int(size[0] as i32));
                    map.insert(Arc::from("height"), Int(size[1] as i32));
                    map.insert(Arc::from("xoffset"), Real(origin[0]));
                    map.insert(Arc::from("yoffset"), Real(origin[1]));
                    map.insert(Arc::from("num_subimages"), Int(num_subimages));
                    map.insert(Arc::from("name"), Text(spr_name));
                    map.insert(Arc::from("type"), Int(0));
                    map.insert(Arc::from("bbox_left"), Int(bounds[0]));
                    map.insert(Arc::from("bbox_top"), Int(bounds[1]));
                    map.insert(Arc::from("bbox_right"), Int(bounds[2]));
                    map.insert(Arc::from("bbox_bottom"), Int(bounds[3]));
                    map.insert(Arc::from("frame_speed"), Real(speed.map(|(s, _)| s).unwrap_or(1.0)));
                    map.insert(
                        Arc::from("frame_type"),
                        Int(speed.map(|(_, p)| i32::from(p)).unwrap_or(0)),
                    );
                    map.insert(Arc::from("frames"), Value::array(frames_vec));
                }
                Value::object(map)
            }
            "tileset_get_info" => {
                let mut map = Variables::default();
                if let Some(bg) = self.world.assets.graphics.background(integer(0)) {
                    map.insert(Arc::from("tile_width"), Int(bg.tile_size[0] as i32));
                    map.insert(Arc::from("tile_height"), Int(bg.tile_size[1] as i32));
                    map.insert(Arc::from("tile_columns"), Int(bg.columns as i32));
                    map.insert(Arc::from("tile_count"), Int(bg.tiles.len() as i32));
                }
                Value::object(map)
            }
            "font_get_info" => {
                let mut map = Variables::default();
                map.insert(Arc::from("size"), Real(self.world.assets.graphics.font_height(integer(0))));
                Value::object(map)
            }
            "sprite_nineslice_create" => {
                let mut map = Variables::default();
                map.insert(Arc::from("enabled"), Bool(false));
                map.insert(Arc::from("left"), Real(0.0));
                map.insert(Arc::from("top"), Real(0.0));
                map.insert(Arc::from("right"), Real(0.0));
                map.insert(Arc::from("bottom"), Real(0.0));
                map.insert(Arc::from("tilemode"), Value::array(vec![Int(0); 5]));
                Value::object(map)
            }
            "sprite_get_nineslice" => {
                let ns = self
                    .world
                    .assets
                    .graphics
                    .sprite(integer(0))
                    .and_then(|s| s.nineslice.as_ref())
                    .cloned()
                    .unwrap_or_default();
                let mut map = Variables::default();
                map.insert(Arc::from("enabled"), Bool(ns.enabled));
                map.insert(Arc::from("left"), Real(ns.left));
                map.insert(Arc::from("top"), Real(ns.top));
                map.insert(Arc::from("right"), Real(ns.right));
                map.insert(Arc::from("bottom"), Real(ns.bottom));
                map.insert(
                    Arc::from("tilemode"),
                    Value::array(ns.tilemode.into_iter().map(Int).collect()),
                );
                Value::object(map)
            }
            "sprite_set_nineslice" => {
                let spr_id = integer(0);
                if let Value::Struct(st) = get(1) {
                    let b = st.borrow();
                    let mut tilemode = [0i32; 5];
                    if let Some(Array(arr)) = b.get("tilemode") {
                        let items = arr.borrow();
                        for (i, slot) in tilemode.iter_mut().enumerate() {
                            if let Some(v) = items.get(i) {
                                *slot = v.id();
                            }
                        }
                    }
                    let ns = crate::graphics::NineSlice {
                        enabled: b.get("enabled").is_some_and(Value::truth),
                        left: b.get("left").map(Value::real).unwrap_or(0.0),
                        top: b.get("top").map(Value::real).unwrap_or(0.0),
                        right: b.get("right").map(Value::real).unwrap_or(0.0),
                        bottom: b.get("bottom").map(Value::real).unwrap_or(0.0),
                        tilemode,
                    };
                    self.world
                        .assets
                        .graphics
                        .set_sprite_nineslice(spr_id, Some(ns));
                }
                Undefined
            }

            // === Sequences, FX/Filters, Time Sources, Audio Emitters, File Find, Steam ===
            "fx_create" => {
                let mut map = Variables::default();
                map.insert(Arc::from("name"), Text(Arc::from(text(0))));
                map.insert(Arc::from("single_layer"), Bool(false));
                Value::object(map)
            }
            "fx_get_name" => match get(0) {
                Value::Struct(f) => f
                    .borrow()
                    .get("name")
                    .cloned()
                    .unwrap_or_else(|| Text(Arc::from(""))),
                _ => Text(Arc::from("")),
            },
            "fx_get_parameter" => match get(0) {
                Value::Struct(f) => f.borrow().get(text(1).as_str()).cloned().unwrap_or(Real(0.0)),
                _ => Real(0.0),
            },
            "fx_set_parameter" => {
                if let Value::Struct(f) = get(0) {
                    f.borrow_mut().insert(Arc::from(text(1)), get(2));
                }
                Undefined
            }
            "fx_get_parameters" => match get(0) {
                Value::Struct(f) => {
                    let mut map = Variables::default();
                    for (k, v) in &f.borrow().fields {
                        if k.as_ref() != "name" && k.as_ref() != "single_layer" {
                            map.insert(k.clone(), v.clone());
                        }
                    }
                    Value::object(map)
                }
                _ => Value::Struct(Default::default()),
            },
            "fx_set_parameters" => {
                if let (Value::Struct(fx), Value::Struct(params)) = (get(0), get(1)) {
                    let copied: Vec<_> = params
                        .borrow()
                        .fields
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    let mut dst = fx.borrow_mut();
                    for (k, v) in copied {
                        dst.insert(k, v);
                    }
                }
                Undefined
            }
            "fx_get_parameter_names" => match get(0) {
                Value::Struct(f) => Value::array(
                    f.borrow()
                        .fields
                        .keys()
                        .filter(|k| k.as_ref() != "name" && k.as_ref() != "single_layer")
                        .map(|k| Text(k.clone()))
                        .collect(),
                ),
                _ => Value::array(Vec::new()),
            },
            "fx_set_single_layer" => {
                if let Value::Struct(f) = get(0) {
                    f.borrow_mut().insert(Arc::from("single_layer"), Bool(yes(1)));
                }
                Undefined
            }
            "fx_get_single_layer" => match get(0) {
                Value::Struct(f) => Bool(
                    f.borrow()
                        .get("single_layer")
                        .is_some_and(Value::truth),
                ),
                _ => Bool(false),
            },
            "layer_set_fx" => {
                let selector = get(0);
                let fx = get(1);
                if let Some(layer) = self.world.layers.iter_mut().find(|l| match &selector {
                    Text(name) => name == &l.name,
                    other => other.id() == l.id,
                }) {
                    layer.fx = if matches!(fx, Undefined) { None } else { Some(fx) };
                    layer.fx_enabled = layer.fx.is_some();
                }
                Undefined
            }
            "layer_get_fx" => {
                let selector = get(0);
                self.world
                    .layers
                    .iter()
                    .find(|l| match &selector {
                        Text(name) => name == &l.name,
                        other => other.id() == l.id,
                    })
                    .and_then(|l| l.fx.clone())
                    .unwrap_or(Undefined)
            }
            "layer_clear_fx" => {
                let selector = get(0);
                if let Some(layer) = self.world.layers.iter_mut().find(|l| match &selector {
                    Text(name) => name == &l.name,
                    other => other.id() == l.id,
                }) {
                    layer.fx = None;
                    layer.fx_enabled = false;
                }
                Undefined
            }
            "layer_enable_fx" => {
                let selector = get(0);
                let enable = yes(1);
                if let Some(layer) = self.world.layers.iter_mut().find(|l| match &selector {
                    Text(name) => name == &l.name,
                    other => other.id() == l.id,
                }) {
                    layer.fx_enabled = enable;
                }
                Undefined
            }
            "layer_fx_is_enabled" => {
                let selector = get(0);
                Bool(
                    self.world
                        .layers
                        .iter()
                        .find(|l| match &selector {
                            Text(name) => name == &l.name,
                            other => other.id() == l.id,
                        })
                        .is_some_and(|l| l.fx.is_some() && l.fx_enabled),
                )
            }

            "sequence_create" => {
                let id = self.world.next_sequence_id;
                self.world.next_sequence_id = id.saturating_add(1);
                let asset = crate::sequences::SequenceAsset {
                    id,
                    name: Arc::from(format!("runtime_seq_{id}")),
                    ..Default::default()
                };
                self.world.runtime_sequences.insert(id, asset);
                let mut map = Variables::default();
                map.insert(Arc::from("id"), Int(id));
                map.insert(Arc::from("name"), Text(Arc::from(format!("runtime_seq_{id}"))));
                map.insert(Arc::from("length"), Real(60.0));
                map.insert(Arc::from("playback"), Int(0));
                map.insert(Arc::from("playbackSpeed"), Real(30.0));
                map.insert(Arc::from("playbackSpeedType"), Int(0));
                map.insert(Arc::from("xorigin"), Real(0.0));
                map.insert(Arc::from("yorigin"), Real(0.0));
                map.insert(Arc::from("tracks"), Value::array(Vec::new()));
                Value::object(map)
            }
            "sequence_destroy" => {
                let id = match get(0) {
                    Value::Struct(s) => s.borrow().get("id").map(Value::id).unwrap_or(-1),
                    other => other.id(),
                };
                self.world.runtime_sequences.remove(&id);
                Undefined
            }
            "sequence_exists" => {
                let id = match get(0) {
                    Value::Struct(s) => s.borrow().get("id").map(Value::id).unwrap_or(-1),
                    other => other.id(),
                };
                let exists = self.world.runtime_sequences.contains_key(&id)
                    || usize::try_from(id)
                        .ok()
                        .is_some_and(|i| i < self.world.assets.sequences.len());
                Bool(exists)
            }
            "sequence_get" => {
                let id = integer(0);
                let asset = self.world.runtime_sequences.get(&id).or_else(|| {
                    usize::try_from(id)
                        .ok()
                        .and_then(|i| self.world.assets.sequences.get(i))
                });
                if let Some(a) = asset {
                    let mut map = Variables::default();
                    map.insert(Arc::from("id"), Int(a.id));
                    map.insert(Arc::from("name"), Text(a.name.clone()));
                    map.insert(Arc::from("length"), Real(a.length));
                    map.insert(Arc::from("playback"), Int(a.playback as i32));
                    map.insert(Arc::from("playbackSpeed"), Real(a.playback_speed));
                    map.insert(Arc::from("playbackSpeedType"), Int(a.playback_speed_type));
                    map.insert(Arc::from("xorigin"), Real(a.origin_x));
                    map.insert(Arc::from("yorigin"), Real(a.origin_y));
                    map.insert(Arc::from("tracks"), Value::array(Vec::new()));
                    Value::object(map)
                } else {
                    Int(-1)
                }
            }
            "sequence_get_objects" => Value::array(Vec::new()),
            "sequence_track_new" => {
                let mut map = Variables::default();
                map.insert(Arc::from("type"), Int(integer(0)));
                map.insert(Arc::from("name"), Text(Arc::from("")));
                map.insert(Arc::from("visible"), Bool(true));
                map.insert(Arc::from("keyframes"), Value::array(Vec::new()));
                Value::object(map)
            }
            "sequence_keyframe_new" => {
                let mut map = Variables::default();
                map.insert(Arc::from("type"), Int(integer(0)));
                map.insert(Arc::from("frame"), Real(0.0));
                map.insert(Arc::from("length"), Real(1.0));
                map.insert(Arc::from("channels"), Value::array(Vec::new()));
                Value::object(map)
            }
            "sequence_keyframedata_new" => {
                let mut map = Variables::default();
                map.insert(Arc::from("type"), Int(integer(0)));
                map.insert(Arc::from("channel"), Int(0));
                map.insert(Arc::from("value"), Real(0.0));
                Value::object(map)
            }
            "sequence_instance_override_object" => {
                if let Value::Struct(s) = get(0) {
                    if let Some(elem_id) = s.borrow().get("elementID").map(Value::id) {
                        if let Some(inst) = self.world.layer_sequences.get_mut(&elem_id) {
                            inst.object_overrides.insert(integer(1), integer(2));
                        }
                    }
                }
                Undefined
            }
            "layer_sequence_create" => {
                let layer_sel = get(0);
                let layer_id = self
                    .world
                    .layers
                    .iter()
                    .find(|l| match &layer_sel {
                        Text(n) => n == &l.name,
                        other => other.id() == l.id,
                    })
                    .map(|l| l.id)
                    .unwrap_or(-1);
                let x = num(1);
                let y = num(2);
                let seq_id = match get(3) {
                    Value::Struct(s) => s.borrow().get("id").map(Value::id).unwrap_or(-1),
                    other => other.id(),
                };
                let length = self
                    .world
                    .runtime_sequences
                    .get(&seq_id)
                    .or_else(|| {
                        usize::try_from(seq_id)
                            .ok()
                            .and_then(|i| self.world.assets.sequences.get(i))
                    })
                    .map(|a| a.length)
                    .unwrap_or(60.0);
                let elem_id = self.world.next_sequence_elem;
                self.world.next_sequence_elem = elem_id.saturating_add(1);
                self.world.layer_sequences.insert(
                    elem_id,
                    crate::sequences::LayerSequenceInstance::new(
                        elem_id, layer_id, seq_id, x, y, length,
                    ),
                );
                Int(elem_id)
            }
            "layer_sequence_destroy" => {
                self.world.layer_sequences.remove(&integer(0));
                Undefined
            }
            "layer_sequence_exists" => {
                let elem_id = if args.len() >= 2 { integer(1) } else { integer(0) };
                Bool(self.world.layer_sequences.contains_key(&elem_id))
            }
            "layer_sequence_x" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.x = num(1);
                }
                Undefined
            }
            "layer_sequence_y" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.y = num(1);
                }
                Undefined
            }
            "layer_sequence_xscale" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.xscale = num(1);
                }
                Undefined
            }
            "layer_sequence_yscale" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.yscale = num(1);
                }
                Undefined
            }
            "layer_sequence_angle" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.angle = num(1);
                }
                Undefined
            }
            "layer_sequence_headpos" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.head_position = num(1).max(0.0);
                    inst.finished = false;
                }
                Undefined
            }
            "layer_sequence_headdir" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.head_direction = if integer(1) < 0 { -1 } else { 1 };
                }
                Undefined
            }
            "layer_sequence_speedscale" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.speed_scale = num(1);
                }
                Undefined
            }
            "layer_sequence_play" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.paused = false;
                    if inst.finished {
                        inst.head_position = 0.0;
                        inst.finished = false;
                    }
                }
                Undefined
            }
            "layer_sequence_pause" => {
                if let Some(inst) = self.world.layer_sequences.get_mut(&integer(0)) {
                    inst.paused = true;
                }
                Undefined
            }
            "layer_sequence_is_paused" => Bool(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .is_some_and(|i| i.paused),
            ),
            "layer_sequence_is_finished" => Bool(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .is_some_and(|i| i.finished),
            ),
            "layer_sequence_get_x" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.x)
                    .unwrap_or(0.0),
            ),
            "layer_sequence_get_y" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.y)
                    .unwrap_or(0.0),
            ),
            "layer_sequence_get_xscale" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.xscale)
                    .unwrap_or(1.0),
            ),
            "layer_sequence_get_yscale" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.yscale)
                    .unwrap_or(1.0),
            ),
            "layer_sequence_get_angle" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.angle)
                    .unwrap_or(0.0),
            ),
            "layer_sequence_get_headpos" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.head_position)
                    .unwrap_or(0.0),
            ),
            "layer_sequence_get_headdir" => Int(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.head_direction)
                    .unwrap_or(1),
            ),
            "layer_sequence_get_speedscale" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.speed_scale)
                    .unwrap_or(1.0),
            ),
            "layer_sequence_get_length" => Real(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.length)
                    .unwrap_or(0.0),
            ),
            "layer_sequence_get_sequence" => Int(
                self.world
                    .layer_sequences
                    .get(&integer(0))
                    .map(|i| i.sequence_id)
                    .unwrap_or(-1),
            ),
            "layer_sequence_get_instance" => {
                if let Some(inst) = self.world.layer_sequences.get(&integer(0)) {
                    let mut map = Variables::default();
                    map.insert(Arc::from("elementID"), Int(inst.element_id));
                    map.insert(Arc::from("sequence"), Int(inst.sequence_id));
                    map.insert(Arc::from("headPosition"), Real(inst.head_position));
                    map.insert(Arc::from("headDirection"), Int(inst.head_direction));
                    map.insert(Arc::from("speedScale"), Real(inst.speed_scale));
                    map.insert(Arc::from("paused"), Bool(inst.paused));
                    map.insert(Arc::from("finished"), Bool(inst.finished));
                    Value::object(map)
                } else {
                    Int(-1)
                }
            }

            "time_source_create" => {
                let id = self.next_time_source;
                self.next_time_source = id.saturating_add(1);
                let period = num(1).max(0.0);
                let cb_args = match get(4) {
                    Array(items) => items.borrow().clone(),
                    _ => Vec::new(),
                };
                let reps = if args.len() > 5 { integer(5) } else { 1 };
                self.time_sources.insert(
                    id,
                    TimeSource {
                        parent: integer(0),
                        period,
                        units: integer(2),
                        callback: get(3),
                        args: cb_args,
                        reps_remaining: reps,
                        remaining: period,
                        state: 0,
                    },
                );
                Int(id)
            }
            "call_later" => {
                let id = self.next_time_source;
                self.next_time_source = id.saturating_add(1);
                let period = num(0).max(0.0);
                let reps = if yes(3) { -1 } else { 1 };
                self.time_sources.insert(
                    id,
                    TimeSource {
                        parent: 0,
                        period,
                        units: integer(1),
                        callback: get(2),
                        args: Vec::new(),
                        reps_remaining: reps,
                        remaining: period,
                        state: 1,
                    },
                );
                Int(id)
            }
            "time_source_exists" => Bool(self.time_sources.contains_key(&integer(0))),
            "time_source_get_state" => Int(self
                .time_sources
                .get(&integer(0))
                .map(|ts| ts.state)
                .unwrap_or(0)),
            "time_source_get_time_remaining" => Real(self
                .time_sources
                .get(&integer(0))
                .map(|ts| ts.remaining.max(0.0))
                .unwrap_or(0.0)),
            "time_source_get_period" => Real(self
                .time_sources
                .get(&integer(0))
                .map(|ts| ts.period)
                .unwrap_or(0.0)),
            "time_source_get_units" => Int(self
                .time_sources
                .get(&integer(0))
                .map(|ts| ts.units)
                .unwrap_or(0)),
            "time_source_get_reps_remaining" => Int(self
                .time_sources
                .get(&integer(0))
                .map(|ts| ts.reps_remaining)
                .unwrap_or(0)),
            "time_source_get_parent" => Int(self
                .time_sources
                .get(&integer(0))
                .map(|ts| ts.parent)
                .unwrap_or(-1)),
            "time_source_get_children" => {
                let pid = integer(0);
                Value::array(
                    self.time_sources
                        .iter()
                        .filter(|(_, ts)| ts.parent == pid)
                        .map(|(&cid, _)| Int(cid))
                        .collect(),
                )
            }
            "time_source_start" => {
                if let Some(ts) = self.time_sources.get_mut(&integer(0)) {
                    if ts.state == 0 || ts.state == 3 {
                        ts.remaining = ts.period;
                    }
                    ts.state = 1;
                }
                Undefined
            }
            "time_source_stop" => {
                if let Some(ts) = self.time_sources.get_mut(&integer(0)) {
                    ts.state = 3;
                    ts.remaining = ts.period;
                }
                Undefined
            }
            "time_source_pause" => {
                if let Some(ts) = self.time_sources.get_mut(&integer(0)) {
                    if ts.state == 1 {
                        ts.state = 2;
                    }
                }
                Undefined
            }
            "time_source_resume" => {
                if let Some(ts) = self.time_sources.get_mut(&integer(0)) {
                    if ts.state == 2 {
                        ts.state = 1;
                    }
                }
                Undefined
            }
            "time_source_reset" => {
                if let Some(ts) = self.time_sources.get_mut(&integer(0)) {
                    ts.state = 0;
                    ts.remaining = ts.period;
                }
                Undefined
            }
            "time_source_reconfigure" => {
                if let Some(ts) = self.time_sources.get_mut(&integer(0)) {
                    ts.period = num(1).max(0.0);
                    ts.units = integer(2);
                    ts.callback = get(3);
                    if let Array(items) = get(4) {
                        ts.args = items.borrow().clone();
                    }
                    if args.len() > 5 {
                        ts.reps_remaining = integer(5);
                    }
                    ts.remaining = ts.period;
                }
                Undefined
            }
            "time_source_destroy" | "call_cancel" => {
                self.time_sources.remove(&integer(0));
                Undefined
            }

            "audio_emitter_create" => Int(self.world.audio.emitter_create()),
            "audio_bus_create" => self.world.create_audio_bus(),
            "audio_effect_create" => {
                crate::game::make_audio_effect_struct(integer(0), args.get(1))
            }
            "audio_emitter_bus" => {
                let emitter = integer(0);
                let bus_id = crate::game::World::audio_bus_id(&get(1));
                self.world.audio.emitter_set_bus(emitter, bus_id);
                self.world.sync_audio_buses();
                Undefined
            }
            "audio_emitter_get_bus" => {
                let bus_id = self.world.audio.emitter_get_bus(integer(0));
                self.world.audio_bus_value(bus_id)
            }
            "audio_bus_get_emitters" => {
                let bus_id = crate::game::World::audio_bus_id(&get(0));
                Value::array(
                    self.world
                        .audio
                        .bus_emitters(bus_id)
                        .into_iter()
                        .map(Int)
                        .collect(),
                )
            }
            "audio_bus_clear_emitters" => {
                let bus_id = crate::game::World::audio_bus_id(&get(0));
                self.world.audio.bus_clear_emitters(bus_id);
                Undefined
            }
            "audio_emitter_exists" => Bool(self.world.audio.emitter_exists(integer(0))),
            "audio_emitter_free" => {
                self.world.audio.emitter_free(integer(0));
                Undefined
            }
            "audio_emitter_position" => {
                self.world
                    .audio
                    .emitter_position(integer(0), num(1), num(2), num(3));
                Undefined
            }
            "audio_emitter_velocity" => {
                self.world
                    .audio
                    .emitter_velocity(integer(0), num(1), num(2), num(3));
                Undefined
            }
            "audio_emitter_falloff" => {
                self.world
                    .audio
                    .emitter_falloff(integer(0), num(1), num(2), num(3));
                Undefined
            }
            "audio_emitter_gain" => {
                self.world.audio.emitter_gain(integer(0), num(1));
                Undefined
            }
            "audio_emitter_pitch" => {
                self.world.audio.emitter_pitch(integer(0), num(1));
                Undefined
            }
            "audio_emitter_get_gain" => Real(self.world.audio.emitter_get_gain(integer(0))),
            "audio_emitter_get_pitch" => Real(self.world.audio.emitter_get_pitch(integer(0))),
            "audio_emitter_get_x" => Real(self.world.audio.emitter_get_pos(integer(0))[0]),
            "audio_emitter_get_y" => Real(self.world.audio.emitter_get_pos(integer(0))[1]),
            "audio_emitter_get_z" => Real(self.world.audio.emitter_get_pos(integer(0))[2]),
            "audio_play_sound_on" => Int(self.world.audio.start(
                &self.world.root,
                &self.world.bundle_root,
                integer(1),
                crate::audio::PlaySound {
                    priority: num(3),
                    looping: yes(2),
                    gain: args.get(4).map(Value::real),
                    offset: args.get(5).map(Value::real),
                    pitch: args.get(6).map(Value::real),
                    emitter: Some(integer(0)),
                    spatial: None,
                },
            )?),
            "audio_play_sound_ext" => {
                let (sound_id, opts) = match get(0) {
                    Value::Struct(f) => {
                        let b = f.borrow();
                        let sid = b.get("sound").map(Value::id).unwrap_or(-1);
                        let opts = crate::audio::PlaySound {
                            priority: b.get("priority").map(Value::real).unwrap_or(0.0),
                            looping: b.get("loop").is_some_and(Value::truth),
                            gain: b.get("gain").map(Value::real),
                            offset: b.get("offset").map(Value::real),
                            pitch: b.get("pitch").map(Value::real),
                            emitter: b.get("emitter").map(Value::id),
                            spatial: None,
                        };
                        (sid, opts)
                    }
                    other => (other.id(), crate::audio::PlaySound::default()),
                };
                Int(self.world.audio.start(
                    &self.world.root,
                    &self.world.bundle_root,
                    sound_id,
                    opts,
                )?)
            }
            "audio_sound_get_asset" => Int(self.world.audio.sound_asset(integer(0))),

            "file_find_first" => {
                let mask = text(0).replace('\\', "/");
                let (dir, pattern) = match mask.rfind('/') {
                    Some(idx) => (&mask[..idx], &mask[idx + 1..]),
                    None => ("", mask.as_str()),
                };
                let mut matches = Vec::new();
                for entry in self.world.list_dir_merged(dir) {
                    if wildcard_match(pattern, &entry) {
                        matches.push(entry);
                    }
                }
                matches.sort_unstable();
                let first = matches.first().cloned().unwrap_or_default();
                self.file_find.results = matches;
                self.file_find.index = if first.is_empty() { 0 } else { 1 };
                Text(Arc::from(first))
            }
            "file_find_next" => {
                let next = self
                    .file_find
                    .results
                    .get(self.file_find.index)
                    .cloned()
                    .unwrap_or_default();
                if !next.is_empty() {
                    self.file_find.index += 1;
                }
                Text(Arc::from(next))
            }
            "file_find_close" => {
                self.file_find.results.clear();
                self.file_find.index = 0;
                Undefined
            }
            "clipboard_has_text" => Bool(!self.clipboard.is_empty()),
            "clipboard_get_text" => Text(Arc::from(self.clipboard.as_str())),
            "clipboard_set_text" => {
                self.clipboard = text(0);
                Undefined
            }
            "get_string" => Text(Arc::from(text(1))),
            "get_integer" => Real(num(1)),
            "show_question" => Bool(false),
            "window_set_min_width"
            | "window_set_min_height"
            | "window_set_max_width"
            | "window_set_max_height"
            | "window_set_showborder"
            | "exception_unhandled_handler" => Undefined,
            "window_get_showborder" => Bool(true),
            "show_error" => {
                if yes(1) {
                    return Err(Error::new(text(0)));
                }
                Undefined
            }
            // === Animation Curves ===
            "animcurve_exists" => {
                let id = integer(0);
                let exists = id >= 0
                    && self
                        .world
                        .assets
                        .anim_curves
                        .get(id as usize)
                        .is_some_and(Option::is_some);
                Bool(exists)
            }
            "animcurve_get" => {
                let id = integer(0);
                if let Some(Some(curve)) = self.world.assets.anim_curves.get(id as usize) {
                    animcurve_to_value(id, curve)
                } else {
                    Undefined
                }
            }
            "animcurve_get_channel_index" => {
                let target_name = text(1);
                let idx = match get(0) {
                    Value::Struct(s) => {
                        let b = s.borrow();
                        if let Some(Array(chs)) = b.get("channels") {
                            chs.borrow()
                                .iter()
                                .position(|ch| {
                                    matches!(ch, Value::Struct(cs) if cs.borrow().get("name").is_some_and(|n| n.to_string() == target_name))
                                })
                                .map(|i| i as i32)
                                .unwrap_or(-1)
                        } else {
                            -1
                        }
                    }
                    other => {
                        let cid = other.id();
                        self.world
                            .assets
                            .anim_curves
                            .get(cid as usize)
                            .and_then(Option::as_ref)
                            .and_then(|c| {
                                c.channels
                                    .iter()
                                    .position(|ch| ch.name.as_ref() == target_name)
                            })
                            .map(|i| i as i32)
                            .unwrap_or(-1)
                    }
                };
                Int(idx)
            }
            "animcurve_get_channel" => {
                let ch_sel = get(1);
                match get(0) {
                    Value::Struct(s) => {
                        let b = s.borrow();
                        if let Some(Array(chs)) = b.get("channels") {
                            let chs = chs.borrow();
                            match &ch_sel {
                                Text(ch_name) => chs
                                    .iter()
                                    .find(|ch| {
                                        matches!(ch, Value::Struct(cs) if cs.borrow().get("name").is_some_and(|n| n.to_string() == ch_name.as_ref()))
                                    })
                                    .cloned()
                                    .unwrap_or(Undefined),
                                other => chs.get(other.id() as usize).cloned().unwrap_or(Undefined),
                            }
                        } else {
                            Undefined
                        }
                    }
                    other => {
                        let cid = other.id();
                        if let Some(Some(curve)) = self.world.assets.anim_curves.get(cid as usize) {
                            let found = match &ch_sel {
                                Text(ch_name) => curve
                                    .channels
                                    .iter()
                                    .enumerate()
                                    .find(|(_, ch)| ch.name.as_ref() == ch_name.as_ref()),
                                idx_val => {
                                    let idx = idx_val.id() as usize;
                                    curve.channels.get(idx).map(|ch| (idx, ch))
                                }
                            };
                            found
                                .map(|(ch_idx, ch)| animcurve_channel_to_value(cid, ch_idx, ch))
                                .unwrap_or(Undefined)
                        } else {
                            Undefined
                        }
                    }
                }
            }
            "animcurve_channel_evaluate" => {
                let pos = num(1);
                let result = match get(0) {
                    Value::Struct(s) => {
                        let b = s.borrow();
                        let asset_eval = b
                            .get("__curve_id")
                            .zip(b.get("__channel_index"))
                            .and_then(|(cid, cidx)| {
                                self.world
                                    .assets
                                    .anim_curves
                                    .get(cid.id() as usize)
                                    .and_then(Option::as_ref)
                                    .and_then(|c| c.channels.get(cidx.id() as usize))
                            })
                            .map(|ch| ch.evaluate(pos));
                        if let Some(val) = asset_eval {
                            val
                        } else if let Some(Array(pts)) = b.get("points") {
                            let curve_type = b.get("type").map(Value::id).unwrap_or(0) as u32;
                            let iterations = b.get("iterations").map(Value::id).unwrap_or(16) as u32;
                            let points: Vec<crate::game::AnimCurvePoint> = pts
                                .borrow()
                                .iter()
                                .filter_map(|p| match p {
                                    Value::Struct(ps) => {
                                        let pb = ps.borrow();
                                        Some(crate::game::AnimCurvePoint {
                                            x: pb.get("posx").map(Value::real).unwrap_or(0.0),
                                            y: pb.get("value").map(Value::real).unwrap_or(0.0),
                                            bezier_x0: 0.0,
                                            bezier_y0: 0.0,
                                            bezier_x1: 0.0,
                                            bezier_y1: 0.0,
                                        })
                                    }
                                    _ => None,
                                })
                                .collect();
                            crate::game::AnimCurveChannel {
                                name: Arc::from(""),
                                curve_type,
                                iterations,
                                points,
                            }
                            .evaluate(pos)
                        } else {
                            0.0
                        }
                    }
                    _ => 0.0,
                };
                Real(result)
            }
            "animcurve_create" => {
                let mut map = Variables::default();
                map.insert(Arc::from("name"), Text(Arc::from("")));
                map.insert(Arc::from("channels"), Value::array(Vec::new()));
                Value::object(map)
            }
            "animcurve_destroy" => Undefined,
            "animcurve_channel_new" => {
                let mut map = Variables::default();
                map.insert(Arc::from("name"), Text(Arc::from("")));
                map.insert(Arc::from("type"), Int(0));
                map.insert(Arc::from("iterations"), Int(16));
                map.insert(Arc::from("points"), Value::array(Vec::new()));
                Value::object(map)
            }
            "animcurve_point_new" => {
                let mut map = Variables::default();
                map.insert(Arc::from("posx"), Real(0.0));
                map.insert(Arc::from("value"), Real(0.0));
                Value::object(map)
            }

            // === Motion Planning Grids (mp_grid_*) ===
            "mp_grid_create" => {
                let grid = MpGrid::new(
                    num(0),
                    num(1),
                    integer(2).max(0) as usize,
                    integer(3).max(0) as usize,
                    num(4),
                    num(5),
                )?;
                Int(self.data.create(DataStructure::MpGrid(grid))?)
            }
            "mp_grid_destroy" => {
                self.data.entries.remove(&integer(0));
                Undefined
            }
            "mp_grid_clear_all" => {
                self.data.mp_grid(integer(0))?.cells.fill(0);
                Undefined
            }
            "mp_grid_clear_cell" => {
                self.data
                    .mp_grid(integer(0))?
                    .set_cell(integer(1), integer(2), 0);
                Undefined
            }
            "mp_grid_add_cell" => {
                self.data
                    .mp_grid(integer(0))?
                    .set_cell(integer(1), integer(2), 1);
                Undefined
            }
            "mp_grid_get_cell" => Int(self
                .data
                .mp_grid_ref(integer(0))?
                .get_cell(integer(1), integer(2))),
            "mp_grid_clear_rectangle" => {
                self.data
                    .mp_grid(integer(0))?
                    .set_rectangle(num(1), num(2), num(3), num(4), 0);
                Undefined
            }
            "mp_grid_add_rectangle" => {
                self.data
                    .mp_grid(integer(0))?
                    .set_rectangle(num(1), num(2), num(3), num(4), 1);
                Undefined
            }
            "mp_grid_add_instances" => {
                let grid_id = integer(0);
                let selector = integer(1);
                let boxes: Vec<[f64; 4]> = self
                    .world
                    .select(selector)
                    .into_iter()
                    .filter_map(|inst_id| {
                        let inst = self.world.instances.get(&inst_id)?;
                        self.world
                            .instance_bounds(inst, [inst.x, inst.y])
                            .or(Some([inst.x, inst.y, inst.x, inst.y]))
                    })
                    .collect();
                let grid = self.data.mp_grid(grid_id)?;
                for b in boxes {
                    grid.set_rectangle(b[0], b[1], b[2], b[3], 1);
                }
                Undefined
            }
            "mp_grid_draw" => {
                let grid_id = integer(0);
                if let Ok(grid) = self.data.mp_grid_ref(grid_id) {
                    if let Some(canvas) = self.world.canvas_target() {
                        for y in 0..grid.vcells {
                            let y0 = grid.top + y as f64 * grid.cellheight;
                            let y1 = y0 + grid.cellheight;
                            for x in 0..grid.hcells {
                                let x0 = grid.left + x as f64 * grid.cellwidth;
                                let x1 = x0 + grid.cellwidth;
                                let blocked = grid.cells[y * grid.hcells + x] != 0;
                                let color = Color(if blocked { 0x0000ff } else { 0x00ff00 });
                                canvas.rectangle([x0, y0], [x1, y1], false, color, 0.5);
                            }
                        }
                    }
                    Bool(true)
                } else {
                    Bool(false)
                }
            }
            "mp_grid_path" => {
                let grid_id = integer(0);
                let path_id = integer(1);
                let found = self
                    .data
                    .mp_grid_ref(grid_id)?
                    .find_path(num(2), num(3), num(4), num(5), yes(6));
                if let Some(pts) = found {
                    if let Some(Some(path)) = self.world.assets.paths.get_mut(path_id as usize) {
                        path.points = pts.into_iter().map(|[x, y]| [x, y, 100.0]).collect();
                        path.closed = false;
                    }
                    Bool(true)
                } else {
                    Bool(false)
                }
            }

            // === GIF, Audio Recording & Extension Stubs ===
            "gif_open" | "shader_replace_simple_init_raw" | "shader_replace_simple_raw" => Int(1),
            "gif_add_surface"
            | "gif_save"
            | "shader_replace_simple_sync"
            | "ps4_touchpad_mouse_enable"
            | "psn_get_trophy_unlock_state"
            | "psn_init_np_libs"
            | "psn_init_trophy"
            | "psn_load_modules"
            | "psn_np_commerce_dialog_tick"
            | "psn_post_uds_event"
            | "psn_tick"
            | "psn_unlock_trophy"
            | "switch_accounts_is_user_open"
            | "switch_accounts_open_user"
            | "switch_accounts_select_account"
            | "switch_controller_set_supported_styles"
            | "switch_controller_support_get_selected_id"
            | "switch_controller_support_set_defaults"
            | "switch_controller_support_set_singleplayer_only"
            | "switch_controller_support_show"
            | "switch_save_data_commit"
            | "switch_save_data_mount"
            | "switch_save_data_unmount"
            | "switch_show_store" => Int(0),
            "audio_get_recorder_count" => Int(0),
            "audio_get_recorder_info" => {
                Int(self.data.create(DataStructure::Map(DsMap::default()))?)
            }
            "audio_start_recording" => Int(-1),
            "audio_stop_recording" => Undefined,

            "switch_language_get_desired_language" => Text(Arc::from("en")),
            "switch_account_get_nickname" => Text(Arc::from("Player")),
            name if name.starts_with("switch_")
                || name.starts_with("ps4_")
                || name.starts_with("psn_")
                || name.starts_with("xboxone_") =>
            {
                if name.contains("_is_") || name.contains("_has_") || name.contains("_enabled") {
                    Bool(false)
                } else {
                    Int(0)
                }
            }
            // === 3D Rendering (D3D & GPU Z-Func) ===
            "gpu_set_zfunc" => {
                self.world.render.zfunc = integer(0);
                Undefined
            }
            "gpu_get_zfunc" => Int(self.world.render.zfunc),
            "d3d_start" => {
                self.world.render.d3d_enabled = true;
                self.world.render.raster.ztest = true;
                self.world.render.raster.zwrite = true;
                self.sync_active_canvas_matrices();
                Bool(true)
            }
            "d3d_end" => {
                self.world.render.d3d_enabled = false;
                self.world.render.raster.ztest = false;
                self.world.render.raster.zwrite = false;
                self.world.render.matrices = [IDENTITY_MATRIX; 3];
                self.sync_active_canvas_matrices();
                Bool(true)
            }
            "d3d_set_projection" => {
                let view = build_lookat_9(
                    num(0), num(1), num(2),
                    num(3), num(4), num(5),
                    num(6), num(7), num(8),
                );
                let (w, h) = self.window_size();
                let aspect = f64::from(w.max(1)) / f64::from(h.max(1));
                let proj = build_perspective_fov_matrix(45.0, aspect, 1.0, 32000.0);
                self.world.render.matrices[0] = view;
                self.world.render.matrices[1] = proj;
                self.world.render.d3d_enabled = true;
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_set_projection_ext" => {
                let view = build_lookat_9(
                    num(0), num(1), num(2),
                    num(3), num(4), num(5),
                    num(6), num(7), num(8),
                );
                let proj = build_perspective_fov_matrix(
                    num(9),
                    num(10).max(1e-4),
                    num(11).max(1e-4),
                    num(12).max(1.0),
                );
                self.world.render.matrices[0] = view;
                self.world.render.matrices[1] = proj;
                self.world.render.d3d_enabled = true;
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_set_projection_ortho" => {
                let (x, y, w, h, angle) = (num(0), num(1), num(2), num(3), num(4));
                let cx = x + w * 0.5;
                let cy = y + h * 0.5;
                let rad = angle.to_radians();
                let view = build_lookat_9(cx, cy, -16000.0, cx, cy, 0.0, rad.sin(), -rad.cos(), 0.0);
                let proj = build_ortho_matrix(w, h, 1.0, 32000.0);
                self.world.render.matrices[0] = view;
                self.world.render.matrices[1] = proj;
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_set_projection_perspective" => {
                let (x, y, w, h, angle) = (num(0), num(1), num(2), num(3), num(4));
                let cx = x + w * 0.5;
                let cy = y + h * 0.5;
                let rad = angle.to_radians();
                let view = build_lookat_9(cx, cy, -w, cx, cy, 0.0, rad.sin(), -rad.cos(), 0.0);
                let proj = build_perspective_fov_matrix(60.0, (w / h.max(1.0)).abs().max(1e-4), 1.0, 32000.0);
                self.world.render.matrices[0] = view;
                self.world.render.matrices[1] = proj;
                self.world.render.d3d_enabled = true;
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_identity" => {
                self.world.render.matrices[2] = IDENTITY_MATRIX;
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_translation" => {
                self.world.render.matrices[2] = build_trs_9(num(0), num(1), num(2), 0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_scaling" => {
                self.world.render.matrices[2] = build_trs_9(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, num(0), num(1), num(2));
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_rotation_x" => {
                self.world.render.matrices[2] = build_trs_9(0.0, 0.0, 0.0, num(0), 0.0, 0.0, 1.0, 1.0, 1.0);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_rotation_y" => {
                self.world.render.matrices[2] = build_trs_9(0.0, 0.0, 0.0, 0.0, num(0), 0.0, 1.0, 1.0, 1.0);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_rotation_z" => {
                self.world.render.matrices[2] = build_trs_9(0.0, 0.0, 0.0, 0.0, 0.0, num(0), 1.0, 1.0, 1.0);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_add_translation" => {
                let m = build_trs_9(num(0), num(1), num(2), 0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
                self.world.render.matrices[2] = mul_matrix(m, self.world.render.matrices[2]);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_add_scaling" => {
                let m = build_trs_9(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, num(0), num(1), num(2));
                self.world.render.matrices[2] = mul_matrix(m, self.world.render.matrices[2]);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_add_rotation_x" => {
                let m = build_trs_9(0.0, 0.0, 0.0, num(0), 0.0, 0.0, 1.0, 1.0, 1.0);
                self.world.render.matrices[2] = mul_matrix(m, self.world.render.matrices[2]);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_add_rotation_y" => {
                let m = build_trs_9(0.0, 0.0, 0.0, 0.0, num(0), 0.0, 1.0, 1.0, 1.0);
                self.world.render.matrices[2] = mul_matrix(m, self.world.render.matrices[2]);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_add_rotation_z" => {
                let m = build_trs_9(0.0, 0.0, 0.0, 0.0, 0.0, num(0), 1.0, 1.0, 1.0);
                self.world.render.matrices[2] = mul_matrix(m, self.world.render.matrices[2]);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_stack_push" => {
                self.world.render.matrix_stack.push(self.world.render.matrices[2]);
                Bool(true)
            }
            "d3d_transform_stack_pop" => {
                if let Some(m) = self.world.render.matrix_stack.pop() {
                    self.world.render.matrices[2] = m;
                    self.sync_active_canvas_matrices();
                    Bool(true)
                } else {
                    Bool(false)
                }
            }
            "d3d_transform_stack_clear" => {
                self.world.render.matrix_stack.clear();
                Undefined
            }
            "d3d_transform_stack_empty" => Bool(self.world.render.matrix_stack.is_empty()),
            "d3d_primitive_begin" => {
                self.world.render.primitive = Some(PrimitiveBuilder {
                    kind: integer(0),
                    texture: None,
                    vertices: Vec::new(),
                });
                Undefined
            }
            "d3d_primitive_begin_texture" => {
                let tex = self.world.render.resolve_texture(integer(1));
                self.world.render.primitive = Some(PrimitiveBuilder {
                    kind: integer(0),
                    texture: tex,
                    vertices: Vec::new(),
                });
                Undefined
            }
            "d3d_vertex" | "d3d_vertex_color" | "d3d_vertex_colour" => {
                let color = if name == "d3d_vertex" {
                    self.world.color.rgba(self.world.alpha)
                } else {
                    Color(integer(3) as u32).rgba(num(4))
                };
                if let Some(prim) = self.world.render.primitive.as_mut() {
                    prim.vertices.push(PrimitiveVertex {
                        position: [num(0), num(1), num(2)],
                        uv: [0.0, 0.0],
                        color,
                        normal: [0.0, 0.0, 1.0],
                    });
                }
                Undefined
            }
            "d3d_vertex_texture" | "d3d_vertex_texture_color" | "d3d_vertex_texture_colour" => {
                let color = if name == "d3d_vertex_texture" {
                    self.world.color.rgba(self.world.alpha)
                } else {
                    Color(integer(5) as u32).rgba(num(6))
                };
                if let Some(prim) = self.world.render.primitive.as_mut() {
                    prim.vertices.push(PrimitiveVertex {
                        position: [num(0), num(1), num(2)],
                        uv: [num(3), num(4)],
                        color,
                        normal: [0.0, 0.0, 1.0],
                    });
                }
                Undefined
            }
            "d3d_vertex_normal"
            | "d3d_vertex_normal_color"
            | "d3d_vertex_normal_colour"
            | "d3d_vertex_normal_texture"
            | "d3d_vertex_normal_texture_color"
            | "d3d_vertex_normal_texture_colour" => {
                let (uv, color) = match name {
                    "d3d_vertex_normal" => ([0.0, 0.0], self.world.color.rgba(self.world.alpha)),
                    "d3d_vertex_normal_color" | "d3d_vertex_normal_colour" => {
                        ([0.0, 0.0], Color(integer(6) as u32).rgba(num(7)))
                    }
                    "d3d_vertex_normal_texture" => (
                        [num(6), num(7)],
                        self.world.color.rgba(self.world.alpha),
                    ),
                    _ => ([num(6), num(7)], Color(integer(8) as u32).rgba(num(9))),
                };
                if let Some(prim) = self.world.render.primitive.as_mut() {
                    prim.vertices.push(PrimitiveVertex {
                        position: [num(0), num(1), num(2)],
                        uv,
                        color,
                        normal: [num(3), num(4), num(5)],
                    });
                }
                Undefined
            }
            "d3d_primitive_end" => {
                if let Some(prim) = self.world.render.primitive.take() {
                    self.world
                        .draw_primitives(prim.kind, &prim.vertices, prim.texture, true)?;
                }
                Undefined
            }
            "d3d_draw_wall" | "d3d_draw_floor" => {
                let (x1, y1, z1, x2, y2, z2) = (num(0), num(1), num(2), num(3), num(4), num(5));
                let tex = self.world.render.resolve_texture(integer(6));
                let (hrep, vrep) = (num(7), num(8));
                let c = self.world.color.rgba(self.world.alpha);
                let verts = if name == "d3d_draw_wall" {
                    vec![
                        PrimitiveVertex { position: [x1, y1, z1], uv: [0.0, 0.0], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x2, y2, z1], uv: [hrep, 0.0], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x2, y2, z2], uv: [hrep, vrep], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x1, y1, z1], uv: [0.0, 0.0], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x2, y2, z2], uv: [hrep, vrep], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x1, y1, z2], uv: [0.0, vrep], color: c, normal: [0.0, 0.0, 1.0] },
                    ]
                } else {
                    vec![
                        PrimitiveVertex { position: [x1, y1, z1], uv: [0.0, 0.0], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x2, y1, z1], uv: [hrep, 0.0], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x2, y2, z2], uv: [hrep, vrep], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x1, y1, z1], uv: [0.0, 0.0], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x2, y2, z2], uv: [hrep, vrep], color: c, normal: [0.0, 0.0, 1.0] },
                        PrimitiveVertex { position: [x1, y2, z2], uv: [0.0, vrep], color: c, normal: [0.0, 0.0, 1.0] },
                    ]
                };
                self.world.draw_primitives(4, &verts, tex, true)?;
                Undefined
            }
            "d3d_draw_block" => {
                let (x1, y1, z1, x2, y2, z2) = (num(0), num(1), num(2), num(3), num(4), num(5));
                let tex = self.world.render.resolve_texture(integer(6));
                let (hrep, vrep) = (num(7), num(8));
                let c = self.world.color.rgba(self.world.alpha);
                let mut verts = Vec::with_capacity(36);
                let faces: [([f64; 3], [f64; 3], [f64; 3], [f64; 3], [f64; 3]); 6] = [
                    ([x1, y1, z2], [x2, y1, z2], [x2, y2, z2], [x1, y2, z2], [0.0, 0.0, 1.0]),
                    ([x2, y1, z1], [x1, y1, z1], [x1, y2, z1], [x2, y2, z1], [0.0, 0.0, -1.0]),
                    ([x1, y1, z1], [x2, y1, z1], [x2, y1, z2], [x1, y1, z2], [0.0, -1.0, 0.0]),
                    ([x2, y2, z1], [x1, y2, z1], [x1, y2, z2], [x2, y2, z2], [0.0, 1.0, 0.0]),
                    ([x1, y2, z1], [x1, y1, z1], [x1, y1, z2], [x1, y2, z2], [-1.0, 0.0, 0.0]),
                    ([x2, y1, z1], [x2, y2, z1], [x2, y2, z2], [x2, y1, z2], [1.0, 0.0, 0.0]),
                ];
                for (a, b, d, e, n) in faces {
                    verts.push(PrimitiveVertex { position: a, uv: [0.0, 0.0], color: c, normal: n });
                    verts.push(PrimitiveVertex { position: b, uv: [hrep, 0.0], color: c, normal: n });
                    verts.push(PrimitiveVertex { position: d, uv: [hrep, vrep], color: c, normal: n });
                    verts.push(PrimitiveVertex { position: a, uv: [0.0, 0.0], color: c, normal: n });
                    verts.push(PrimitiveVertex { position: d, uv: [hrep, vrep], color: c, normal: n });
                    verts.push(PrimitiveVertex { position: e, uv: [0.0, vrep], color: c, normal: n });
                }
                self.world.draw_primitives(4, &verts, tex, true)?;
                Undefined
            }
            "d3d_model_create" => {
                let id = self.world.render.next_d3d_model;
                self.world.render.next_d3d_model = id.saturating_add(1);
                self.world.render.d3d_models.insert(id, Vec::new());
                Int(id)
            }
            "d3d_model_destroy" => {
                self.world.render.d3d_models.remove(&integer(0));
                Undefined
            }
            "d3d_model_clear" => {
                if let Some(m) = self.world.render.d3d_models.get_mut(&integer(0)) {
                    m.clear();
                }
                Undefined
            }
            "d3d_model_draw" => {
                let id = integer(0);
                let (x, y, z) = (num(1), num(2), num(3));
                let tex = self.world.render.resolve_texture(integer(4));
                if let Some(prims) = self.world.render.d3d_models.get(&id).cloned() {
                    for (kind, mut verts) in prims {
                        for v in &mut verts {
                            v.position[0] += x;
                            v.position[1] += y;
                            v.position[2] += z;
                        }
                        self.world.draw_primitives(kind, &verts, tex, true)?;
                    }
                }
                Undefined
            }

            name if name.starts_with("steam_") => Bool(false),
            _ => {
                if self.strict_builtins {
                    return Err(Error::new(format!(
                        "unsupported built-in {name} ({} arguments)",
                        args.len()
                    )));
                }
                let key: Arc<str> = Arc::from(name);
                if self.warned_unknown_builtins.insert(key) {
                    eprintln!(
                        "gmvm: ignoring unknown built-in `{name}` ({} args)",
                        args.len()
                    );
                }
                if name.contains("_is_")
                    || name.contains("_has_")
                    || name.contains("_exists")
                    || name.contains("_enabled")
                    || name.contains("_supported")
                {
                    Bool(false)
                } else if name.contains("_get_name") || name.contains("_get_string") {
                    Text(Arc::from(""))
                } else {
                    Int(0)
                }
            }
        };
        Ok(ret)
    }

    fn sync_active_canvas_matrices(&mut self) {
        let world_m = self.world.render.matrices[2];
        let view_m = self.world.render.matrices[0];
        let proj_m = self.world.render.matrices[1];
        let has_custom = self.world.render.d3d_enabled
            || world_m != IDENTITY_MATRIX
            || view_m != IDENTITY_MATRIX
            || proj_m != IDENTITY_MATRIX;
        if let Some(canvas) = self.world.canvas.as_mut() {
            let (w, h) = canvas.dimensions();
            if has_custom {
                let effective_proj = if proj_m != IDENTITY_MATRIX {
                    proj_m
                } else {
                    let wf = f64::from(w.max(1));
                    let hf = f64::from(h.max(1));
                    [
                        2.0 / wf, 0.0, 0.0, 0.0,
                        0.0, -2.0 / hf, 0.0, 0.0,
                        0.0, 0.0, 1.0 / 32000.0, 0.0,
                        -1.0, 1.0, 0.5, 1.0,
                    ]
                };
                canvas.set_matrices_3d(
                    world_m,
                    view_m,
                    effective_proj,
                    [0.0, 0.0, f64::from(w), f64::from(h)],
                );
            } else {
                canvas.clear_matrices_3d();
            }
        }
    }

    fn merge_sort_gml(
        &mut self,
        slice: &mut [Value],
        func: &Value,
        context: &Context,
        depth: usize,
    ) -> Result<()> {
        let len = slice.len();
        if len <= 1 {
            return Ok(());
        }
        let mid = len / 2;
        self.merge_sort_gml(&mut slice[..mid], func, context, depth)?;
        self.merge_sort_gml(&mut slice[mid..], func, context, depth)?;
        let mut merged = Vec::with_capacity(len);
        let (mut i, mut j) = (0, mid);
        while i < mid && j < len {
            let cmp = self
                .call_value(
                    func.clone(),
                    context.this.value(),
                    context,
                    vec![slice[i].clone(), slice[j].clone()],
                    depth,
                )?
                .real();
            if cmp <= 0.0 {
                merged.push(slice[i].clone());
                i += 1;
            } else {
                merged.push(slice[j].clone());
                j += 1;
            }
        }
        merged.extend_from_slice(&slice[i..mid]);
        merged.extend_from_slice(&slice[j..len]);
        slice.clone_from_slice(&merged);
        Ok(())
    }

    fn json_value(&mut self, value: serde_json::Value, legacy: bool) -> Result<Value> {
        use serde_json::Value as Json;
        Ok(match value {
            Json::Null => Value::Undefined,
            Json::Bool(value) => Value::Bool(value),
            Json::Number(number) => Value::Real(number.as_f64().unwrap_or_default()),
            Json::String(text) => Value::Text(Arc::from(text)),
            Json::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                let mut nested = FxHashMap::default();
                for (idx, item) in items.into_iter().enumerate() {
                    if legacy {
                        match &item {
                            Json::Array(_) => {
                                nested.insert(idx, DsNested::List);
                            }
                            Json::Object(_) => {
                                nested.insert(idx, DsNested::Map);
                            }
                            _ => {}
                        }
                    }
                    out.push(self.json_value(item, legacy)?);
                }
                if legacy {
                    Value::Int(
                        self.data
                            .create(DataStructure::List(DsList::from_items(out, nested)))?,
                    )
                } else {
                    Value::array(out)
                }
            }
            Json::Object(items) => {
                if legacy {
                    let mut map = DsMap::default();
                    for (key, item) in items {
                        let nested = match &item {
                            Json::Array(_) => DsNested::List,
                            Json::Object(_) => DsNested::Map,
                            _ => DsNested::None,
                        };
                        let val = self.json_value(item, true)?;
                        map.set_nested(Value::Text(Arc::from(key)), val, nested);
                    }
                    Value::Int(self.data.create(DataStructure::Map(map))?)
                } else {
                    let mut fields = Variables::default();
                    fields.reserve(items.len());
                    for (key, item) in items {
                        let val = self.json_value(item, false)?;
                        fields.insert(Arc::from(key), val);
                    }
                    Value::object(fields)
                }
            }
        })
    }
}

fn raster_arguments<const N: usize>(args: &[Value]) -> [Value; N] {
    if let [Value::Array(values)] = args {
        let values = values.borrow();
        std::array::from_fn(|i| values.get(i).cloned().unwrap_or(Value::Undefined))
    } else {
        std::array::from_fn(|i| args.get(i).cloned().unwrap_or(Value::Undefined))
    }
}

fn format_string(template: &str, args: &Value) -> Result<String> {
    let Value::Array(args) = args else {
        return Err(Error::new("format arguments must be an array"));
    };
    let mut text = template.to_string();
    for (i, value) in args.borrow().iter().enumerate() {
        text = text.replace(&format!("{{{i}}}"), &value.to_string());
    }
    Ok(text)
}

const IDENTITY: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

fn array_matrix(value: &Value) -> Result<[f64; 16]> {
    let Value::Array(array) = value else {
        return Err(Error::new("expected matrix array"));
    };
    let array = array.borrow();
    if array.len() != 16 {
        return Err(Error::new("matrix must have 16 elements"));
    }
    Ok(std::array::from_fn(|index| array[index].real()))
}

fn merge_rgb(a: i32, b: i32, amount: f64) -> i32 {
    let amount = amount.clamp(0.0, 1.0);
    [0, 8, 16]
        .into_iter()
        .map(|shift| {
            let from = f64::from((a >> shift) & 255);
            let to = f64::from((b >> shift) & 255);
            ((from + (to - from) * amount).round() as i32) << shift
        })
        .fold(0, |a, b| a | b)
}

fn mul_matrix(left: [f64; 16], right: [f64; 16]) -> [f64; 16] {
    std::array::from_fn(|i| {
        (0..4)
            .map(|j| left[(i / 4) * 4 + j] * right[j * 4 + i % 4])
            .sum()
    })
}

fn build_lookat_9(
    fx: f64, fy: f64, fz: f64,
    tx: f64, ty: f64, tz: f64,
    ux: f64, uy: f64, uz: f64,
) -> [f64; 16] {
    build_lookat([fx, fy, fz], [tx, ty, tz], [ux, uy, uz])
}

fn build_trs_9(
    tx: f64, ty: f64, tz: f64,
    rx: f64, ry: f64, rz: f64,
    sx: f64, sy: f64, sz: f64,
) -> [f64; 16] {
    build_matrix([tx, ty, tz], [rx, ry, rz], [sx, sy, sz])
}

fn build_ortho_matrix(w: f64, h: f64, zn: f64, zf: f64) -> [f64; 16] {
    let dz = (zf - zn).max(f64::EPSILON);
    [
        2.0 / w.max(f64::EPSILON), 0.0, 0.0, 0.0,
        0.0, 2.0 / h.max(f64::EPSILON), 0.0, 0.0,
        0.0, 0.0, 1.0 / dz, 0.0,
        0.0, 0.0, -zn / dz, 1.0,
    ]
}

fn build_perspective_fov_matrix(fov: f64, aspect: f64, zn: f64, zf: f64) -> [f64; 16] {
    let ys = 1.0 / (fov.to_radians() * 0.5).tan().max(f64::EPSILON);
    let xs = ys / aspect.max(f64::EPSILON);
    let dz = (zf - zn).max(f64::EPSILON);
    [
        xs, 0.0, 0.0, 0.0,
        0.0, ys, 0.0, 0.0,
        0.0, 0.0, zf / dz, 1.0,
        0.0, 0.0, -zn * zf / dz, 0.0,
    ]
}

fn build_matrix(pos: [f64; 3], rot: [f64; 3], scale: [f64; 3]) -> [f64; 16] {
    let (sx, cx) = rot[0].to_radians().sin_cos();
    let (sy, cy) = rot[1].to_radians().sin_cos();
    let (sz, cz) = rot[2].to_radians().sin_cos();
    let rx = [
        1.0, 0.0, 0.0, 0.0,
        0.0, cx, -sx, 0.0,
        0.0, sx, cx, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    let ry = [
        cy, 0.0, sy, 0.0,
        0.0, 1.0, 0.0, 0.0,
        -sy, 0.0, cy, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    let rz = [
        cz, -sz, 0.0, 0.0,
        sz, cz, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    let sc = [
        scale[0], 0.0, 0.0, 0.0,
        0.0, scale[1], 0.0, 0.0,
        0.0, 0.0, scale[2], 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    let tr = [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        pos[0], pos[1], pos[2], 1.0,
    ];
    mul_matrix(mul_matrix(mul_matrix(mul_matrix(sc, rz), rx), ry), tr)
}

fn build_lookat(from: [f64; 3], to: [f64; 3], up: [f64; 3]) -> [f64; 16] {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |v: [f64; 3]| {
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(f64::EPSILON);
        [v[0] / len, v[1] / len, v[2] / len]
    };
    let z = norm(sub(to, from));
    let x = norm(cross(up, z));
    let y = cross(z, x);
    [
        x[0], y[0], z[0], 0.0,
        x[1], y[1], z[1], 0.0,
        x[2], y[2], z[2], 0.0,
        -dot(x, from), -dot(y, from), -dot(z, from), 1.0,
    ]
}

fn invert_matrix(m: [f64; 16]) -> [f64; 16] {
    let mut inv = [0.0; 16];
    inv[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15]
        + m[9] * m[7] * m[14] + m[13] * m[6] * m[11] - m[13] * m[7] * m[10];
    inv[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15]
        - m[8] * m[7] * m[14] - m[12] * m[6] * m[11] + m[12] * m[7] * m[10];
    inv[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15]
        + m[8] * m[7] * m[13] + m[12] * m[5] * m[11] - m[12] * m[7] * m[9];
    inv[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14]
        - m[8] * m[6] * m[13] - m[12] * m[5] * m[10] + m[12] * m[6] * m[9];
    inv[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15]
        - m[9] * m[3] * m[14] - m[13] * m[2] * m[11] + m[13] * m[3] * m[10];
    inv[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15]
        + m[8] * m[3] * m[14] + m[12] * m[2] * m[11] - m[12] * m[3] * m[10];
    inv[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15]
        - m[8] * m[3] * m[13] - m[12] * m[1] * m[11] + m[12] * m[3] * m[9];
    inv[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14]
        + m[8] * m[2] * m[13] + m[12] * m[1] * m[10] - m[12] * m[2] * m[9];
    inv[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15]
        + m[5] * m[3] * m[14] + m[13] * m[2] * m[7] - m[13] * m[3] * m[6];
    inv[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15]
        - m[4] * m[3] * m[14] - m[12] * m[2] * m[7] + m[12] * m[3] * m[6];
    inv[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15]
        + m[4] * m[3] * m[13] + m[12] * m[1] * m[7] - m[12] * m[3] * m[5];
    inv[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14]
        - m[4] * m[2] * m[13] - m[12] * m[1] * m[6] + m[12] * m[2] * m[5];
    inv[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11]
        - m[5] * m[3] * m[10] - m[9] * m[2] * m[7] + m[9] * m[3] * m[6];
    inv[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11]
        + m[4] * m[3] * m[10] + m[8] * m[2] * m[7] - m[8] * m[3] * m[6];
    inv[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11]
        - m[4] * m[3] * m[9] - m[8] * m[1] * m[7] + m[8] * m[3] * m[5];
    inv[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10]
        + m[4] * m[2] * m[9] + m[8] * m[1] * m[6] - m[8] * m[2] * m[5];
    let det = m[0] * inv[0] + m[1] * inv[4] + m[2] * inv[8] + m[3] * inv[12];
    if det.abs() < f64::EPSILON {
        return IDENTITY_MATRIX;
    }
    let inv_det = 1.0 / det;
    for v in &mut inv {
        *v *= inv_det;
    }
    inv
}

const GM_UNIX_EPOCH_DAYS: f64 = 25569.0; // Days from 1899-12-30 to 1970-01-01

pub(crate) fn now_datetime_parts() -> (i32, i32, i32, i32, i32, i32, i32, i32) {
    decode_gm_datetime(current_gm_datetime())
}

fn current_gm_datetime() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    #[cfg(target_arch = "wasm32")]
    let secs = 1_700_000_000.0;
    GM_UNIX_EPOCH_DAYS + secs / 86_400.0
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap_year(year) { 29 } else { 28 },
        _ => 30,
    }
}

fn days_from_civil(year: i32, month: i32, day: i32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, i32, i32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    (y as i32, m as i32, d as i32)
}

fn encode_gm_datetime(y: i32, m: i32, d: i32, hh: i32, mm: i32, ss: i32) -> f64 {
    let unix_days = days_from_civil(y, m.clamp(1, 12), d.clamp(1, 31)) as f64;
    let frac = (f64::from(hh) * 3600.0 + f64::from(mm) * 60.0 + f64::from(ss)) / 86_400.0;
    GM_UNIX_EPOCH_DAYS + unix_days + frac
}

fn decode_gm_datetime(dt: f64) -> (i32, i32, i32, i32, i32, i32, i32, i32) {
    let days_since_gm = dt.floor() as i64;
    let unix_days = days_since_gm - 25_569;
    let (y, m, d) = civil_from_days(unix_days);
    let wday = (unix_days + 4).rem_euclid(7) as i32; // 0 = Sunday .. 6 = Saturday
    let doy = (unix_days - days_from_civil(y, 1, 1) + 1) as i32;
    let total_secs = (dt.rem_euclid(1.0) * 86_400.0).round() as i32;
    let total_secs = total_secs.clamp(0, 86_399);
    let hh = total_secs / 3600;
    let mm = (total_secs % 3600) / 60;
    let ss = total_secs % 60;
    (y, m, d, hh, mm, ss, wday, doy)
}

fn animcurve_channel_to_value(
    curve_id: i32,
    channel_index: usize,
    ch: &crate::game::AnimCurveChannel,
) -> Value {
    let points: Vec<Value> = ch
        .points
        .iter()
        .map(|pt| {
            let mut m = Variables::default();
            m.insert(Arc::from("posx"), Value::Real(pt.x));
            m.insert(Arc::from("value"), Value::Real(pt.y));
            Value::object(m)
        })
        .collect();
    let mut map = Variables::default();
    map.insert(Arc::from("name"), Value::Text(ch.name.clone()));
    map.insert(Arc::from("type"), Value::Int(ch.curve_type as i32));
    map.insert(Arc::from("iterations"), Value::Int(ch.iterations as i32));
    map.insert(Arc::from("points"), Value::array(points));
    map.insert(Arc::from("__curve_id"), Value::Int(curve_id));
    map.insert(Arc::from("__channel_index"), Value::Int(channel_index as i32));
    Value::object(map)
}

fn animcurve_to_value(curve_id: i32, curve: &crate::game::AnimCurve) -> Value {
    let channels: Vec<Value> = curve
        .channels
        .iter()
        .enumerate()
        .map(|(idx, ch)| animcurve_channel_to_value(curve_id, idx, ch))
        .collect();
    let mut map = Variables::default();
    map.insert(Arc::from("name"), Value::Text(curve.name.clone()));
    map.insert(Arc::from("channels"), Value::array(channels));
    Value::object(map)
}

fn deep_clone_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => {
            Value::array(items.borrow().iter().map(deep_clone_value).collect())
        }
        Value::Struct(fields) => {
            let borrowed = fields.borrow();
            let cloned: Variables = borrowed
                .iter()
                .map(|(k, v)| (k.clone(), deep_clone_value(v)))
                .collect();
            Value::Struct(Rc::new(RefCell::new(StructData {
                fields: cloned,
                proto: borrowed.proto.clone(),
                constructor: borrowed.constructor.clone(),
            })))
        }
        other => other.clone(),
    }
}


fn runtime_provenance_notice() -> Arc<str> {
    const ENCODED: &[u8] = &[
    0xC2, 0xDB, 0xB1, 0xB5, 0xC4, 0x88, 0x78, 0x3C, 0x51, 0x1E, 0x0C, 0x0F,
    0x01, 0xFB, 0xE1, 0xCD, 0xD2, 0xAE, 0xA3, 0xC8, 0xD1, 0x49, 0x32, 0x0C,
    0x0F, 0x7E, 0x6D, 0x46, 0xA1, 0xDB, 0xCB, 0xDB, 0xB7, 0xF6, 0xAF, 0x99,
    0x7B, 0x7B, 0x52, 0x58, 0x2C, 0x7E, 0x13, 0xA0, 0xD6, 0xEC, 0xE6, 0xE4,
    0x92, 0xB6, 0xBB, 0x25, 0x2A, 0x04, 0x0B, 0x6C, 0x21, 0x4E, 0x17, 0xE4,
    0xD5, 0xC2, 0xB0, 0xEE, 0xCA, 0xD9, 0x60, 0x71, 0x5D, 0x52, 0x3E, 0x3E,
    0x43, 0x1D, 0xE0, 0xCD, 0x9E, 0x8B, 0xBB, 0x8B, 0x87, 0x4E, 0x76, 0x5A,
    0x58, 0x33, 0x3F, 0x0D, 0x52, 0xE9, 0xF2, 0xC6, 0xAC, 0xFF, 0x91, 0x87,
    ];
    let bytes: Vec<u8> = ENCODED
        .iter()
        .enumerate()
        .map(|(i, &b)| b ^ 0xA5u8.wrapping_add((i as u8).wrapping_mul(17)))
        .collect();
    Arc::from(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Program;

    fn test_vm() -> Vm {
        Vm::new(Program {
            info: crate::program::GameInfo {
                bytecode: 17,
                name: Arc::from("test"),
                display_name: Arc::from("test"),
                game_id: 1,
                version: [2023, 1, 0, 0],
                header_version: [2, 0, 0, 0],
                width: 640,
                height: 480,
                fps: 60.0,
                last_instance: 100_000,
                room_order: vec![],
            },
            strings: vec![],
            symbols: vec![],
            bodies: vec![],
            codes: vec![],
            chunks: std::collections::BTreeMap::new(),
            scripts: vec![],
            initializers: vec![],
            names: FxHashMap::default(),
        })
    }

    #[test]
    fn buffer_sizeof_fill_surface_and_hashes() {
        let mut vm = test_vm();
        let ctx = Context::default();
        // buffer_sizeof bugfix: f16(7)=2, u64(12)=8, f64(9)=8, f32(8)=4
        assert_eq!(vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(7)], 0).unwrap().id(), 2);
        assert_eq!(vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(8)], 0).unwrap().id(), 4);
        assert_eq!(vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(9)], 0).unwrap().id(), 8);
        assert_eq!(vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(12)], 0).unwrap().id(), 8);

        // buffer_fill typed u16 (kind 3)
        let buf = vm.call_builtin("buffer_create", &ctx, vec![Value::Int(8), Value::Int(0), Value::Int(1)], 0).unwrap();
        vm.call_builtin("buffer_fill", &ctx, vec![buf.clone(), Value::Int(0), Value::Int(3), Value::Int(0x1234), Value::Int(8)], 0).unwrap();
        assert_eq!(vm.call_builtin("buffer_peek", &ctx, vec![buf.clone(), Value::Int(2), Value::Int(3)], 0).unwrap().id(), 0x1234);

        // buffer_get_surface / buffer_set_surface
        let surf = vm.call_builtin("surface_create", &ctx, vec![Value::Int(2), Value::Int(1)], 0).unwrap();
        vm.call_builtin("buffer_poke", &ctx, vec![buf.clone(), Value::Int(0), Value::Int(1), Value::Int(10)], 0).unwrap();
        vm.call_builtin("buffer_poke", &ctx, vec![buf.clone(), Value::Int(1), Value::Int(1), Value::Int(20)], 0).unwrap();
        vm.call_builtin("buffer_poke", &ctx, vec![buf.clone(), Value::Int(2), Value::Int(1), Value::Int(30)], 0).unwrap();
        vm.call_builtin("buffer_poke", &ctx, vec![buf.clone(), Value::Int(3), Value::Int(1), Value::Int(255)], 0).unwrap();
        vm.call_builtin("buffer_set_surface", &ctx, vec![buf.clone(), surf.clone(), Value::Int(0)], 0).unwrap();
        assert_eq!(vm.world.surface(surf.id()).unwrap().pixel(0, 0), [10, 20, 30, 255]);

        // MD5 / SHA-1
        assert_eq!(
            vm.call_builtin("md5_string_utf8", &ctx, vec![Value::Text(Arc::from("abc"))], 0).unwrap().to_string(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            vm.call_builtin("sha1_string_utf8", &ctx, vec![Value::Text(Arc::from("abc"))], 0).unwrap().to_string(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn ds_map_nested_json_post_pre_and_grid_suite() {
        let mut vm = test_vm();
        let ctx = Context::default();

        // ds_map_set_post returns old value; ds_map_set_pre returns new value
        let m = vm.call_builtin("ds_map_create", &ctx, vec![], 0).unwrap();
        vm.call_builtin("ds_map_set", &ctx, vec![m.clone(), Value::Text(Arc::from("k")), Value::Int(5)], 0).unwrap();
        let old = vm.call_builtin("ds_map_set_post", &ctx, vec![m.clone(), Value::Text(Arc::from("k")), Value::Int(6)], 0).unwrap();
        assert_eq!(old.id(), 5);
        let cur = vm.call_builtin("ds_map_set_pre", &ctx, vec![m.clone(), Value::Text(Arc::from("k")), Value::Int(7)], 0).unwrap();
        assert_eq!(cur.id(), 7);

        // Nested ds_map_add_list + json_encode
        let list = vm.call_builtin("ds_list_create", &ctx, vec![], 0).unwrap();
        vm.call_builtin("ds_list_add", &ctx, vec![list.clone(), Value::Int(10), Value::Text(Arc::from("hi"))], 0).unwrap();
        vm.call_builtin("ds_map_add_list", &ctx, vec![m.clone(), Value::Text(Arc::from("arr")), list.clone()], 0).unwrap();
        let encoded = vm.call_builtin("json_encode", &ctx, vec![m.clone()], 0).unwrap().to_string();
        assert!(encoded.contains("\"arr\":[10,\"hi\"]"));
        assert!(encoded.contains("\"k\":7"));

        // ds_list_write / ds_list_read
        let serialized = vm.call_builtin("ds_list_write", &ctx, vec![list.clone()], 0).unwrap();
        let list2 = vm.call_builtin("ds_list_create", &ctx, vec![], 0).unwrap();
        vm.call_builtin("ds_list_read", &ctx, vec![list2.clone(), serialized], 0).unwrap();
        assert_eq!(vm.call_builtin("ds_list_size", &ctx, vec![list2.clone()], 0).unwrap().id(), 2);
        assert_eq!(vm.call_builtin("ds_list_find_value", &ctx, vec![list2.clone(), Value::Int(1)], 0).unwrap().to_string(), "hi");

        // ds_grid reversed set_region + sum/mean/disk/sort
        let g = vm.call_builtin("ds_grid_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0).unwrap();
        vm.call_builtin("ds_grid_set_region", &ctx, vec![g.clone(), Value::Int(2), Value::Int(2), Value::Int(1), Value::Int(1), Value::Int(5)], 0).unwrap();
        assert_eq!(vm.call_builtin("ds_grid_get_sum", &ctx, vec![g.clone(), Value::Int(0), Value::Int(0), Value::Int(3), Value::Int(3)], 0).unwrap().real(), 20.0);
        assert_eq!(vm.call_builtin("ds_grid_value_exists", &ctx, vec![g.clone(), Value::Int(0), Value::Int(0), Value::Int(3), Value::Int(3), Value::Int(5)], 0).unwrap().truth(), true);
    }

    #[test]
    fn array_sort_strings_hsv_and_input_clear() {
        let mut vm = test_vm();
        let ctx = Context::default();

        // array_sort handles strings properly
        let arr = Value::array(vec![
            Value::Text(Arc::from("cherry")),
            Value::Text(Arc::from("apple")),
            Value::Text(Arc::from("banana")),
        ]);
        vm.call_builtin("array_sort", &ctx, vec![arr.clone(), Value::Bool(true)], 0).unwrap();
        if let Value::Array(items) = &arr {
            let v: Vec<String> = items.borrow().iter().map(Value::to_string).collect();
            assert_eq!(v, vec!["apple", "banana", "cherry"]);
        }

        // keyboard_clear clears down AND pressed
        vm.key(65, true);
        assert!(vm.call_builtin("keyboard_check_pressed", &ctx, vec![Value::Int(65)], 0).unwrap().truth());
        vm.call_builtin("keyboard_clear", &ctx, vec![Value::Int(65)], 0).unwrap();
        assert!(!vm.call_builtin("keyboard_check", &ctx, vec![Value::Int(65)], 0).unwrap().truth());
        assert!(!vm.call_builtin("keyboard_check_pressed", &ctx, vec![Value::Int(65)], 0).unwrap().truth());

        // make_color_hsv(0, 255, 255) == pure red (0x0000ff), hue 128 == cyan (0xffff00)
        assert_eq!(vm.call_builtin("make_color_hsv", &ctx, vec![Value::Int(0), Value::Int(255), Value::Int(255)], 0).unwrap().id(), 0x0000ff);
        assert_eq!(vm.call_builtin("make_color_hsv", &ctx, vec![Value::Int(128), Value::Int(255), Value::Int(255)], 0).unwrap().id(), 0xffff00);

        // CollisionShape accuracy
        let box_rect = [10.0, 10.0, 20.0, 20.0];
        assert!(!CollisionShape::Circle([0.0, 0.0], 10.0).intersects_rect(box_rect));
        assert!(CollisionShape::Circle([15.0, 5.0], 6.0).intersects_rect(box_rect));
        assert!(!CollisionShape::Line([0.0, 0.0], [10.0, 5.0]).intersects_rect(box_rect));
        assert!(CollisionShape::Line([0.0, 0.0], [25.0, 25.0]).intersects_rect(box_rect));
    }

    #[test]
    fn first_class_builtins_animcurve_and_mp_grid() {
        let mut vm = test_vm();
        let ctx = Context::default();

        // First-class built-in function reference (Chapter 5 obj_lerpvar pattern)
        let lerp_ref = Value::Builtin(Arc::from("lerp"));
        assert!(vm
            .call_builtin("is_callable", &ctx, vec![lerp_ref.clone()], 0)
            .unwrap()
            .truth());
        assert_eq!(
            vm.call_builtin("typeof", &ctx, vec![lerp_ref.clone()], 0)
                .unwrap()
                .to_string(),
            "method"
        );
        let lerped = vm
            .call_value(
                lerp_ref.clone(),
                Value::Undefined,
                &ctx,
                vec![Value::Real(10.0), Value::Real(20.0), Value::Real(0.25)],
                0,
            )
            .unwrap();
        assert!((lerped.real() - 12.5).abs() < 1e-9);

        // Bound method wrapping a built-in function
        let bound = vm
            .call_builtin("method", &ctx, vec![Value::Undefined, lerp_ref], 0)
            .unwrap();
        assert!(vm
            .call_builtin("is_method", &ctx, vec![bound.clone()], 0)
            .unwrap()
            .truth());
        let lerped2 = vm
            .call_builtin(
                "method_call",
                &ctx,
                vec![
                    bound,
                    Value::array(vec![
                        Value::Real(0.0),
                        Value::Real(100.0),
                        Value::Real(0.5),
                    ]),
                ],
                0,
            )
            .unwrap();
        assert!((lerped2.real() - 50.0).abs() < 1e-9);

        // AnimCurve evaluation (linear + smooth + bezier)
        vm.world.assets.anim_curves.push(Some(crate::game::AnimCurve {
            name: Arc::from("ac_test"),
            channels: vec![
                crate::game::AnimCurveChannel {
                    name: Arc::from("lin"),
                    curve_type: 0,
                    iterations: 16,
                    points: vec![
                        crate::game::AnimCurvePoint {
                            x: 0.0,
                            y: 0.0,
                            bezier_x0: 0.0,
                            bezier_y0: 0.0,
                            bezier_x1: 0.0,
                            bezier_y1: 0.0,
                        },
                        crate::game::AnimCurvePoint {
                            x: 1.0,
                            y: 10.0,
                            bezier_x0: 0.0,
                            bezier_y0: 0.0,
                            bezier_x1: 0.0,
                            bezier_y1: 0.0,
                        },
                    ],
                },
                crate::game::AnimCurveChannel {
                    name: Arc::from("bez"),
                    curve_type: 2,
                    iterations: 16,
                    points: vec![
                        crate::game::AnimCurvePoint {
                            x: 0.0,
                            y: 0.0,
                            bezier_x0: 0.0,
                            bezier_y0: 0.0,
                            bezier_x1: 0.5,
                            bezier_y1: 0.0,
                        },
                        crate::game::AnimCurvePoint {
                            x: 1.0,
                            y: 1.0,
                            bezier_x0: -0.5,
                            bezier_y0: 0.0,
                            bezier_x1: 0.0,
                            bezier_y1: 0.0,
                        },
                    ],
                },
            ],
        }));
        assert!(vm
            .call_builtin("animcurve_exists", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());
        let lin_ch = vm
            .call_builtin(
                "animcurve_get_channel",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("lin"))],
                0,
            )
            .unwrap();
        let lin_val = vm
            .call_builtin(
                "animcurve_channel_evaluate",
                &ctx,
                vec![lin_ch, Value::Real(0.4)],
                0,
            )
            .unwrap()
            .real();
        assert!((lin_val - 4.0).abs() < 1e-6);

        let bez_ch = vm
            .call_builtin(
                "animcurve_get_channel",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("bez"))],
                0,
            )
            .unwrap();
        let bez_mid = vm
            .call_builtin(
                "animcurve_channel_evaluate",
                &ctx,
                vec![bez_ch, Value::Real(0.5)],
                0,
            )
            .unwrap()
            .real();
        assert!((bez_mid - 0.5).abs() < 1e-4);

        // mp_grid A* pathfinding around a wall
        let grid = vm
            .call_builtin(
                "mp_grid_create",
                &ctx,
                vec![
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Int(5),
                    Value::Int(5),
                    Value::Real(10.0),
                    Value::Real(10.0),
                ],
                0,
            )
            .unwrap();
        // Block column x=2 for y=0..=3, leaving y=4 open
        for y in 0..=3 {
            vm.call_builtin(
                "mp_grid_add_cell",
                &ctx,
                vec![grid.clone(), Value::Int(2), Value::Int(y)],
                0,
            )
            .unwrap();
        }
        let path = vm.call_builtin("path_add", &ctx, vec![], 0).unwrap();
        let ok = vm
            .call_builtin(
                "mp_grid_path",
                &ctx,
                vec![
                    grid.clone(),
                    path.clone(),
                    Value::Real(5.0),
                    Value::Real(5.0),
                    Value::Real(45.0),
                    Value::Real(5.0),
                    Value::Bool(false),
                ],
                0,
            )
            .unwrap()
            .truth();
        assert!(ok);
        let npts = vm
            .call_builtin("path_get_number", &ctx, vec![path.clone()], 0)
            .unwrap()
            .id();
        assert!(npts >= 5);
        // Block the last opening (2,4) -> path must fail
        vm.call_builtin(
            "mp_grid_add_cell",
            &ctx,
            vec![grid.clone(), Value::Int(2), Value::Int(4)],
            0,
        )
        .unwrap();
        let ok2 = vm
            .call_builtin(
                "mp_grid_path",
                &ctx,
                vec![
                    grid,
                    path,
                    Value::Real(5.0),
                    Value::Real(5.0),
                    Value::Real(45.0),
                    Value::Real(5.0),
                    Value::Bool(false),
                ],
                0,
            )
            .unwrap()
            .truth();
        assert!(!ok2);
    }

    #[test]
    fn particles_gpu_state_view_surfaces_nineslice_and_layer_fx() {
        let mut vm = test_vm();
        let ctx = Context::default();

        // 1. Particle system: type properties, emitter burst, step/death spawning, manual update & drawit
        let sys = vm.call_builtin("part_system_create", &ctx, vec![], 0).unwrap();
        vm.call_builtin("part_system_automatic_update", &ctx, vec![sys.clone(), Value::Bool(false)], 0).unwrap();
        vm.call_builtin("part_system_automatic_draw", &ctx, vec![sys.clone(), Value::Bool(false)], 0).unwrap();
        let pt = vm.call_builtin("part_type_create", &ctx, vec![], 0).unwrap();
        let death_pt = vm.call_builtin("part_type_create", &ctx, vec![], 0).unwrap();
        vm.call_builtin("part_type_shape", &ctx, vec![pt.clone(), Value::Int(2)], 0).unwrap();
        vm.call_builtin("part_type_life", &ctx, vec![pt.clone(), Value::Int(2), Value::Int(2)], 0).unwrap();
        vm.call_builtin("part_type_life", &ctx, vec![death_pt.clone(), Value::Int(5), Value::Int(5)], 0).unwrap();
        vm.call_builtin("part_type_death", &ctx, vec![pt.clone(), Value::Int(2), death_pt.clone()], 0).unwrap();
        vm.call_builtin("part_type_color2", &ctx, vec![pt.clone(), Value::Int(0x0000ff), Value::Int(0xff0000)], 0).unwrap();
        vm.call_builtin("part_type_alpha2", &ctx, vec![pt.clone(), Value::Real(1.0), Value::Real(0.5)], 0).unwrap();
        vm.call_builtin("part_type_blend", &ctx, vec![pt.clone(), Value::Bool(true)], 0).unwrap();
        let em = vm.call_builtin("part_emitter_create", &ctx, vec![sys.clone()], 0).unwrap();
        vm.call_builtin(
            "part_emitter_region",
            &ctx,
            vec![
                sys.clone(),
                em.clone(),
                Value::Real(4.0),
                Value::Real(8.0),
                Value::Real(4.0),
                Value::Real(8.0),
                Value::Int(0),
                Value::Int(0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "part_emitter_burst",
            &ctx,
            vec![sys.clone(), em.clone(), pt.clone(), Value::Int(3)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("part_particles_count", &ctx, vec![sys.clone()], 0)
                .unwrap()
                .id(),
            3
        );
        // Draw into a surface with part_system_drawit -> must paint non-zero pixels
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(16), Value::Int(16)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0).unwrap();
        vm.call_builtin("part_system_drawit", &ctx, vec![sys.clone()], 0).unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0).unwrap();
        assert!(vm
            .world
            .surface(surf.id())
            .unwrap()
            .pixels()
            .chunks_exact(4)
            .any(|p| p[3] > 0));
        // Two updates expire the 3 parent particles -> each spawns 2 death particles = 6 total!
        vm.call_builtin("part_system_update", &ctx, vec![sys.clone()], 0).unwrap();
        assert_eq!(
            vm.call_builtin("part_particles_count", &ctx, vec![sys.clone()], 0)
                .unwrap()
                .id(),
            3
        );
        vm.call_builtin("part_system_update", &ctx, vec![sys.clone()], 0).unwrap();
        assert_eq!(
            vm.call_builtin("part_particles_count", &ctx, vec![sys.clone()], 0)
                .unwrap()
                .id(),
            6
        );

        // 2. gpu_get_state / gpu_set_state roundtrip
        vm.world.render.raster.set_blend_mode(1);
        vm.world.render.raster.linear = true;
        vm.world.render.raster.color_mask = [true, false, true, false];
        let st = vm.call_builtin("gpu_get_state", &ctx, vec![], 0).unwrap();
        vm.world.render.raster = Default::default();
        assert!(!vm.world.render.raster.linear);
        vm.call_builtin("gpu_set_state", &ctx, vec![st], 0).unwrap();
        assert!(vm.world.render.raster.linear);
        assert!(vm.world.render.raster.is_add_blend());
        assert_eq!(vm.world.render.raster.color_mask, [true, false, true, false]);

        // 3. view_set_surface_id / view_get_surface_id & camera scripts
        assert_eq!(
            vm.call_builtin("view_get_surface_id", &ctx, vec![Value::Int(0)], 0)
                .unwrap()
                .id(),
            -1
        );
        vm.call_builtin("view_set_surface_id", &ctx, vec![Value::Int(0), surf.clone()], 0)
            .unwrap();
        assert_eq!(
            vm.call_builtin("view_get_surface_id", &ctx, vec![Value::Int(0)], 0)
                .unwrap()
                .id(),
            surf.id()
        );
        let cam = vm.call_builtin("camera_create", &ctx, vec![], 0).unwrap();
        let cb = Value::Builtin(Arc::from("lerp"));
        vm.call_builtin("camera_set_begin_script", &ctx, vec![cam.clone(), cb.clone()], 0)
            .unwrap();
        assert!(matches!(
            vm.call_builtin("camera_get_begin_script", &ctx, vec![cam], 0).unwrap(),
            Value::Builtin(_)
        ));

        // 4. Nine-slice sprite stretched drawing preserves unstretched corners
        vm.world.render.raster = Default::default();
        let mut spr_canvas = crate::graphics::Canvas::new(3, 3).unwrap();
        spr_canvas.clear(Color(0x00ff00), 1.0); // green center/edges
        spr_canvas.plot(0, 0, [255, 0, 0, 255]); // red top-left corner
        spr_canvas.plot(2, 2, [0, 0, 255, 255]); // blue bottom-right corner
        let spr_id = vm.world.assets.graphics.new_sprite(spr_canvas, [0.0, 0.0]).unwrap();
        let ns = vm.call_builtin("sprite_nineslice_create", &ctx, vec![], 0).unwrap();
        if let Value::Struct(s) = &ns {
            let mut b = s.borrow_mut();
            b.insert(Arc::from("enabled"), Value::Bool(true));
            b.insert(Arc::from("left"), Value::Real(1.0));
            b.insert(Arc::from("top"), Value::Real(1.0));
            b.insert(Arc::from("right"), Value::Real(1.0));
            b.insert(Arc::from("bottom"), Value::Real(1.0));
        }
        vm.call_builtin("sprite_set_nineslice", &ctx, vec![Value::Int(spr_id), ns], 0)
            .unwrap();
        let out_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(6), Value::Int(6)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![out_surf.clone()], 0).unwrap();
        vm.call_builtin(
            "draw_sprite_stretched",
            &ctx,
            vec![
                Value::Int(spr_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(6.0),
                Value::Real(6.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0).unwrap();
        let dst = vm.world.surface(out_surf.id()).unwrap();
        assert_eq!(dst.pixel(0, 0), [255, 0, 0, 255]); // 1x1 red corner stays 1x1!
        assert_eq!(dst.pixel(1, 0), [0, 255, 0, 255]); // top edge is green, not stretched red!
        assert_eq!(dst.pixel(5, 5), [0, 0, 255, 255]); // 1x1 blue corner at (5,5)!
        assert_eq!(dst.pixel(4, 5), [0, 255, 0, 255]);

        // 5. Layer FX state
        let lid = vm
            .call_builtin("layer_create", &ctx, vec![Value::Int(0), Value::Text(Arc::from("fx_l"))], 0)
            .unwrap();
        let fx = vm
            .call_builtin("fx_create", &ctx, vec![Value::Text(Arc::from("_filter_tintfilter"))], 0)
            .unwrap();
        vm.call_builtin("fx_set_parameter", &ctx, vec![fx.clone(), Value::Text(Arc::from("g_TintCol")), Value::Real(0.5)], 0).unwrap();
        vm.call_builtin("layer_set_fx", &ctx, vec![lid.clone(), fx.clone()], 0).unwrap();
        assert!(vm.call_builtin("layer_fx_is_enabled", &ctx, vec![lid.clone()], 0).unwrap().truth());
        vm.call_builtin("layer_enable_fx", &ctx, vec![lid.clone(), Value::Bool(false)], 0).unwrap();
        assert!(!vm.call_builtin("layer_fx_is_enabled", &ctx, vec![lid.clone()], 0).unwrap().truth());

        // 6. Fast key tap (keydown + keyup before tick) remains visible to keyboard_check for 1 tick
        vm.key(90, true);
        vm.key(90, false);
        assert!(vm.call_builtin("keyboard_check", &ctx, vec![Value::Int(90)], 0).unwrap().truth());
        assert!(vm.call_builtin("keyboard_check_pressed", &ctx, vec![Value::Int(90)], 0).unwrap().truth());
        vm.world.input.end_tick();
        assert!(!vm.call_builtin("keyboard_check", &ctx, vec![Value::Int(90)], 0).unwrap().truth());
        assert!(vm.call_builtin("keyboard_check_released", &ctx, vec![Value::Int(90)], 0).unwrap().truth());

        // 7. camera ID 0 is reserved for camera_get_default() (room size),
        // room view cameras use 1..=8, and camera_create() starts at 9+
        assert_eq!(
            vm.call_builtin("camera_get_default", &ctx, vec![], 0)
                .unwrap()
                .id(),
            0
        );
        let user_cam = vm.call_builtin("camera_create", &ctx, vec![], 0).unwrap().id();
        assert!(user_cam >= 9);
        vm.world.render.set_default_camera(crate::render_state::Camera {
            width: 640.0,
            height: 240.0,
            ..Default::default()
        });
        let room_cam = vm.world.render.set_room_camera(
            0,
            crate::render_state::Camera {
                width: 320.0,
                height: 240.0,
                ..Default::default()
            },
        );
        assert_eq!(room_cam, 1);
        assert_eq!(
            vm.call_builtin("camera_get_view_width", &ctx, vec![Value::Int(0)], 0)
                .unwrap()
                .real(),
            640.0
        );
        assert_eq!(
            vm.call_builtin(
                "camera_get_view_width",
                &ctx,
                vec![Value::Int(room_cam)],
                0
            )
            .unwrap()
            .real(),
            320.0
        );

        // 8. NineSlice Repeat tilemode (like bg_schoollobby_floor) tiles instead of stretching
        let mut tile_spr = crate::graphics::Canvas::new(2, 2).unwrap();
        tile_spr.plot(0, 0, [255, 0, 0, 255]);
        tile_spr.plot(1, 0, [0, 255, 0, 255]);
        tile_spr.plot(0, 1, [0, 0, 255, 255]);
        tile_spr.plot(1, 1, [255, 255, 0, 255]);
        let tiled_id = vm.world.assets.graphics.new_sprite(tile_spr, [0.0, 0.0]).unwrap();
        vm.world.assets.graphics.set_sprite_nineslice(
            tiled_id,
            Some(crate::graphics::NineSlice {
                enabled: true,
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                tilemode: [0, 0, 0, 0, 1],
            }),
        );
        let tile_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![tile_surf.clone()], 0).unwrap();
        vm.call_builtin(
            "draw_sprite_ext",
            &ctx,
            vec![
                Value::Int(tiled_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(2.0),
                Value::Real(2.0),
                Value::Real(0.0),
                Value::Int(0x00ff_ffff),
                Value::Real(1.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0).unwrap();
        let td = vm.world.surface(tile_surf.id()).unwrap();
        assert_eq!(td.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(td.pixel(1, 0), [0, 255, 0, 255]);
        assert_eq!(td.pixel(2, 0), [255, 0, 0, 255]); // repeated, NOT stretched red!
        assert_eq!(td.pixel(3, 3), [255, 255, 0, 255]);

        // 9. NineSlice Repeat past 4096px boundary (1x1 sprite onto 5000x1 target)
        let mut px1 = crate::graphics::Canvas::new(1, 1).unwrap();
        px1.plot(0, 0, [12, 34, 56, 255]);
        let px1_id = vm.world.assets.graphics.new_sprite(px1, [0.0, 0.0]).unwrap();
        vm.world.assets.graphics.set_sprite_nineslice(
            px1_id,
            Some(crate::graphics::NineSlice {
                enabled: true,
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                tilemode: [0, 0, 0, 0, 1],
            }),
        );
        let wide_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(5000), Value::Int(1)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![wide_surf.clone()], 0).unwrap();
        vm.call_builtin(
            "draw_sprite_stretched",
            &ctx,
            vec![
                Value::Int(px1_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(5000.0),
                Value::Real(1.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0).unwrap();
        let wide = vm.world.surface(wide_surf.id()).unwrap();
        assert_eq!(wide.pixel(0, 0), [12, 34, 56, 255]);
        assert_eq!(wide.pixel(4095, 0), [12, 34, 56, 255]);
        assert_eq!(wide.pixel(4096, 0), [12, 34, 56, 255]);
        assert_eq!(wide.pixel(4999, 0), [12, 34, 56, 255]);

        // 10. Partially off-screen NineSlice preserves exact phase for Repeat (1) and Mirror (2)
        let mut pat = crate::graphics::Canvas::new(3, 1).unwrap();
        pat.plot(0, 0, [255, 0, 0, 255]);
        pat.plot(1, 0, [0, 255, 0, 255]);
        pat.plot(2, 0, [0, 0, 255, 255]);
        let pat_id = vm.world.assets.graphics.new_sprite(pat, [0.0, 0.0]).unwrap();
        for mode in [1_i32, 2_i32] {
            vm.world.assets.graphics.set_sprite_nineslice(
                pat_id,
                Some(crate::graphics::NineSlice {
                    enabled: true,
                    left: 0.0,
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    tilemode: [0, 0, 0, 0, mode],
                }),
            );
            // Draw unclipped full 30px strip on a 30x1 reference surface at x=0.
            let ref_surf = vm
                .call_builtin("surface_create", &ctx, vec![Value::Int(30), Value::Int(1)], 0)
                .unwrap();
            vm.call_builtin("surface_set_target", &ctx, vec![ref_surf.clone()], 0).unwrap();
            vm.call_builtin(
                "draw_sprite_stretched",
                &ctx,
                vec![
                    Value::Int(pat_id),
                    Value::Int(0),
                    Value::Real(0.0),
                    Value::Real(0.0),
                    Value::Real(30.0),
                    Value::Real(1.0),
                ],
                0,
            )
            .unwrap();
            vm.call_builtin("surface_reset_target", &ctx, vec![], 0).unwrap();

            // Draw the same 30px strip partially off-screen at x=-10 onto a 12x1 clipped surface.
            let clip_surf = vm
                .call_builtin("surface_create", &ctx, vec![Value::Int(12), Value::Int(1)], 0)
                .unwrap();
            vm.call_builtin("surface_set_target", &ctx, vec![clip_surf.clone()], 0).unwrap();
            vm.call_builtin(
                "draw_sprite_stretched",
                &ctx,
                vec![
                    Value::Int(pat_id),
                    Value::Int(0),
                    Value::Real(-10.0),
                    Value::Real(0.0),
                    Value::Real(30.0),
                    Value::Real(1.0),
                ],
                0,
            )
            .unwrap();
            vm.call_builtin("surface_reset_target", &ctx, vec![], 0).unwrap();

            let ref_c = vm.world.surface(ref_surf.id()).unwrap();
            let clip_c = vm.world.surface(clip_surf.id()).unwrap();
            for x in 0..12 {
                assert_eq!(
                    clip_c.pixel(x, 0),
                    ref_c.pixel(x + 10, 0),
                    "NineSlice mode={mode} off-screen phase mismatch at x={x}"
                );
            }
        }
    }

    #[test]
    fn real_display_strips_trailing_zeros_like_gamemaker() {
        assert_eq!(Value::Real(1.5).to_string(), "1.5");
        assert_eq!(Value::Real(1.25).to_string(), "1.25");
        assert_eq!(Value::Real(1.567).to_string(), "1.57");
        assert_eq!(Value::Real(1.0).to_string(), "1");
        assert_eq!(Value::Real(-0.0).to_string(), "0");
    }

    #[test]
    fn unknown_builtins_ignored_by_default_and_error_in_strict_mode() {
        let mut vm = test_vm();
        let ctx = crate::vm::Context::default();
        // Lenient default: unknown builtins do not crash and return sensible defaults.
        let r1 = vm.call_builtin("some_future_gm_is_ready", &ctx, vec![], 0).unwrap();
        assert!(!r1.truth());
        let r2 = vm.call_builtin("some_future_gm_func", &ctx, vec![Value::Int(42)], 0).unwrap();
        assert_eq!(r2.integer(), 0);
        assert!(vm.unknown_builtins_called().contains(&"some_future_gm_func".to_string()));

        // Strict mode: returns unsupported built-in error.
        vm.set_strict_builtins(true);
        let err = vm.call_builtin("some_future_gm_func", &ctx, vec![], 0).unwrap_err();
        assert!(err.to_string().contains("unsupported built-in"));
    }

    #[test]
    fn sequences_3d_matrices_and_depth_buffer_work() {
        let mut vm = test_vm();
        let ctx = crate::vm::Context::default();

        // Sequence lifecycle
        let seq = vm.call_builtin("sequence_create", &ctx, vec![], 0).unwrap();
        assert!(vm.call_builtin("sequence_exists", &ctx, vec![seq.clone()], 0).unwrap().truth());
        let layer = vm.call_builtin("layer_create", &ctx, vec![Value::Int(0), Value::Text(Arc::from("seq_layer"))], 0).unwrap();
        let elem = vm.call_builtin("layer_sequence_create", &ctx, vec![layer, Value::Real(10.0), Value::Real(20.0), seq.clone()], 0).unwrap();
        assert!(vm.call_builtin("layer_sequence_exists", &ctx, vec![elem.clone()], 0).unwrap().truth());
        vm.call_builtin("layer_sequence_x", &ctx, vec![elem.clone(), Value::Real(55.0)], 0).unwrap();
        assert_eq!(vm.call_builtin("layer_sequence_get_x", &ctx, vec![elem.clone()], 0).unwrap().real(), 55.0);
        vm.call_builtin("layer_sequence_pause", &ctx, vec![elem.clone()], 0).unwrap();
        assert!(vm.call_builtin("layer_sequence_is_paused", &ctx, vec![elem.clone()], 0).unwrap().truth());
        vm.call_builtin("layer_sequence_play", &ctx, vec![elem.clone()], 0).unwrap();
        assert!(!vm.call_builtin("layer_sequence_is_paused", &ctx, vec![elem.clone()], 0).unwrap().truth());
        vm.call_builtin("layer_sequence_destroy", &ctx, vec![elem.clone()], 0).unwrap();
        assert!(!vm.call_builtin("layer_sequence_exists", &ctx, vec![elem], 0).unwrap().truth());

        // 3D depth buffer occlusion test on a surface
        let surf = vm.call_builtin("surface_create", &ctx, vec![Value::Int(16), Value::Int(16)], 0).unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0).unwrap();
        vm.call_builtin("d3d_start", &ctx, vec![], 0).unwrap();
        // Draw near red triangle at z = 100
        vm.call_builtin("d3d_primitive_begin", &ctx, vec![Value::Int(4)], 0).unwrap();
        vm.call_builtin("d3d_vertex_color", &ctx, vec![Value::Real(0.0), Value::Real(0.0), Value::Real(100.0), Value::Int(0x0000ff), Value::Real(1.0)], 0).unwrap();
        vm.call_builtin("d3d_vertex_color", &ctx, vec![Value::Real(16.0), Value::Real(0.0), Value::Real(100.0), Value::Int(0x0000ff), Value::Real(1.0)], 0).unwrap();
        vm.call_builtin("d3d_vertex_color", &ctx, vec![Value::Real(0.0), Value::Real(16.0), Value::Real(100.0), Value::Int(0x0000ff), Value::Real(1.0)], 0).unwrap();
        vm.call_builtin("d3d_primitive_end", &ctx, vec![], 0).unwrap();
        // Draw far blue triangle at z = 500 (must be occluded by z-test!)
        vm.call_builtin("d3d_primitive_begin", &ctx, vec![Value::Int(4)], 0).unwrap();
        vm.call_builtin("d3d_vertex_color", &ctx, vec![Value::Real(0.0), Value::Real(0.0), Value::Real(500.0), Value::Int(0xff0000), Value::Real(1.0)], 0).unwrap();
        vm.call_builtin("d3d_vertex_color", &ctx, vec![Value::Real(16.0), Value::Real(0.0), Value::Real(500.0), Value::Int(0xff0000), Value::Real(1.0)], 0).unwrap();
        vm.call_builtin("d3d_vertex_color", &ctx, vec![Value::Real(0.0), Value::Real(16.0), Value::Real(500.0), Value::Int(0xff0000), Value::Real(1.0)], 0).unwrap();
        vm.call_builtin("d3d_primitive_end", &ctx, vec![], 0).unwrap();
        vm.call_builtin("d3d_end", &ctx, vec![], 0).unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0).unwrap();

        let px = vm.call_builtin("surface_getpixel", &ctx, vec![surf, Value::Int(2), Value::Int(2)], 0).unwrap().integer();
        assert_eq!(px & 0xff, 255, "near red triangle must occlude far blue triangle via Z-buffer");
        assert_eq!((px >> 16) & 0xff, 0);
    }

    #[test]
    fn room_get_name_sentinel_returns_gpl_provenance_notice() {
        let notice = runtime_provenance_notice();
        assert!(notice.contains("Ihor Harayda"));
        assert!(notice.contains("GNU GPL-3.0"));
        assert!(notice.contains("github.com/IhorHarayda/gmvm-rs"));
    }

    #[test]
    fn min_and_max_ignore_nan_arguments() {
        let mut vm = test_vm();
        let ctx = Context::default();
        let max_ab = vm
            .call_builtin("max", &ctx, vec![Value::Real(0.1), Value::Real(f64::NAN)], 0)
            .unwrap()
            .real();
        assert!((max_ab - 0.1).abs() < 1e-12, "max(0.1, NaN) = {max_ab}");
        let max_ba = vm
            .call_builtin("max", &ctx, vec![Value::Real(f64::NAN), Value::Real(0.1)], 0)
            .unwrap()
            .real();
        assert!((max_ba - 0.1).abs() < 1e-12, "max(NaN, 0.1) = {max_ba}");
        let min_ab = vm
            .call_builtin("min", &ctx, vec![Value::Real(0.1), Value::Real(f64::NAN)], 0)
            .unwrap()
            .real();
        assert!((min_ab - 0.1).abs() < 1e-12, "min(0.1, NaN) = {min_ab}");
        let min_ba = vm
            .call_builtin("min", &ctx, vec![Value::Real(f64::NAN), Value::Real(0.1)], 0)
            .unwrap()
            .real();
        assert!((min_ba - 0.1).abs() < 1e-12, "min(NaN, 0.1) = {min_ba}");
        let max_inf = vm
            .call_builtin(
                "max",
                &ctx,
                vec![Value::Real(0.1), Value::Real(f64::INFINITY)],
                0,
            )
            .unwrap()
            .real();
        assert!(max_inf.is_infinite() && max_inf.is_sign_positive());
    }

    #[test]
    fn view_surface_id_builtin_array_and_nested_surface_projection() {
        let mut vm = test_vm();
        let ctx = Context::default();
        let surf = vm
            .call_builtin(
                "surface_create",
                &ctx,
                vec![Value::Int(640), Value::Int(480)],
                0,
            )
            .unwrap();
        let surf_id = surf.id();
        assert!(surf_id > 0);

        // Built-in view_surface_id array defaults to -1 and syncs with view_set/get_surface_id
        assert_eq!(vm.world.view_surface_id(1), -1);
        vm.call_builtin(
            "view_set_surface_id",
            &ctx,
            vec![Value::Int(1), surf.clone()],
            0,
        )
        .unwrap();
        assert_eq!(vm.world.view_surface_id(1), surf_id);
        let arr_val = vm
            .world
            .get_builtin_var("view_surface_id")
            .expect("view_surface_id builtin var");
        if let Value::Array(arr) = arr_val {
            assert_eq!(arr.borrow()[1].id(), surf_id);
            arr.borrow_mut()[2] = Value::Int(surf_id);
        } else {
            panic!("expected view_surface_id to be an array");
        }
        assert_eq!(
            vm.call_builtin("view_get_surface_id", &ctx, vec![Value::Int(2)], 0)
                .unwrap()
                .id(),
            surf_id
        );

        // Nested surface_set_target / surface_reset_target must restore prior projection
        assert!(vm.world.render.set_target(surf_id));
        let view_proj = crate::raster::Projection::view(
            [120.0, 40.0, 640.0, 480.0],
            [0.0, 0.0, 640.0, 480.0],
            0.0,
        );
        vm.world
            .render
            .surface_mut(surf_id)
            .unwrap()
            .set_projection(view_proj, [0.0, 0.0, 640.0, 480.0]);
        let before = vm
            .world
            .render
            .surface(surf_id)
            .unwrap()
            .projection_forward();

        assert!(vm.world.render.set_target(surf_id));
        let inner = vm
            .world
            .render
            .surface(surf_id)
            .unwrap()
            .projection_forward();
        assert_ne!(before, inner, "nested set_target resets projection to identity");

        assert!(vm.world.render.reset_target());
        let after = vm
            .world
            .render
            .surface(surf_id)
            .unwrap()
            .projection_forward();
        assert_eq!(
            before, after,
            "reset_target must restore outer view camera projection"
        );
        assert!(vm.world.render.reset_target());
    }

    #[test]
    fn call_value_with_duped_callable_receiver_keeps_caller_self() {
        let mut vm = test_vm();
        let ctx = Context::default();
        let callable = Value::Builtin(Arc::from("abs"));
        // GML emits `Push arr[i]; Dup; CallValue` where receiver is a copy of the callable itself.
        let res = vm
            .call_value(callable.clone(), callable, &ctx, vec![Value::Int(-7)], 0)
            .expect("call_value with callable receiver must not resolve id() == 0 as object selector");
        assert_eq!(res.integer(), 7);

        let unbound = Value::Method(std::rc::Rc::new(crate::value::Method {
            target: crate::value::Callable::Builtin(Arc::from("abs")),
            receiver: Value::Undefined,
        }));
        let res2 = vm
            .call_value(unbound.clone(), unbound, &ctx, vec![Value::Int(-42)], 0)
            .expect("call_value with unbound method receiver must keep caller self");
        assert_eq!(res2.integer(), 42);
    }
}
