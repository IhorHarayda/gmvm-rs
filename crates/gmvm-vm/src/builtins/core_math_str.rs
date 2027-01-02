use super::helpers::*;
use super::*;

impl Vm {
    pub(super) fn call_core_math_str(
        &mut self,
        name: &str,
        context: &Context,
        args: &[Value],
        depth: usize,
    ) -> Result<Option<Value>> {
        #[allow(unused_imports)]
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
        let _ = (&get, &num, &integer, &selector_arg, &yes, &text, id, depth);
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
            "@@NewGMLArray@@" | "__yy_array_create" => Value::array(args.to_vec()),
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
                let args = args.iter().skip(1).cloned().collect();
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
                .iter()
                .cloned()
                .reduce(|a, b| {
                    if b.real() < a.real() || a.real().is_nan() {
                        b
                    } else {
                        a
                    }
                })
                .unwrap_or(Undefined),
            "max" => args
                .iter()
                .cloned()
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
                    return Ok(Some(Int(0)));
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
                        items.extend(args.iter().skip(1).cloned());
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
                    .extend(args.iter().skip(1).cloned());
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
                    return Ok(Some(Undefined));
                };
                if index >= ARRAY_LIMIT {
                    return Ok(Some(Undefined));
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
                    return Ok(Some(Int(-1)));
                };
                let Ok(content) = crate::vfs::read_to_string(path) else {
                    return Ok(Some(Int(-1)));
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
                    return Ok(Some(Undefined));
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
            _ => return Ok(None),
        };
        Ok(Some(ret))
    }
}
