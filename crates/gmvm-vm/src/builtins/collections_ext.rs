use super::helpers::*;
use super::*;

impl Vm {
    pub(super) fn call_collections_ext(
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
        let selector_arg =
            |index: usize| args.get(index).and_then(Value::selector_id).unwrap_or(-4);
        let yes = |index: usize| args.get(index).is_some_and(Value::truth);
        let text = |index: usize| get(index).to_string();
        let id = match context.this {
            Receiver::Instance(id) => Some(id),
            _ => None,
        };
        let _ = (&get, &num, &integer, &selector_arg, &yes, &text, id, depth);
        let ret = match name {
            "array_insert" => {
                if let Array(items) = get(0) {
                    let mut items = items.borrow_mut();
                    let idx = array_index(get(1).integer())?.min(items.len());
                    for (i, val) in args.iter().skip(2).cloned().enumerate() {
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
                    Bool(
                        items
                            .borrow()
                            .iter()
                            .any(|v| v.equal(&needle, self.epsilon)),
                    )
                } else {
                    Bool(false)
                }
            }
            "array_concat" => {
                let mut out = Vec::new();
                for arg in args.iter().cloned() {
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
                let clamp_region = |x1: i32,
                                    y1: i32,
                                    x2: i32,
                                    y2: i32,
                                    w: usize,
                                    h: usize|
                 -> Option<(usize, usize, usize, usize)> {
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
                        let old_val = if x >= 0 && y >= 0 && (x as usize) < *w && (y as usize) < *h
                        {
                            std::mem::replace(
                                &mut cells[y as usize * *w + x as usize],
                                new_val.clone(),
                            )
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
                    "ds_grid_get_sum" | "ds_grid_get_mean" | "ds_grid_get_min"
                    | "ds_grid_get_max" => {
                        let Some((x1, y1, x2, y2)) =
                            clamp_region(integer(1), integer(2), integer(3), integer(4), *w, *h)
                        else {
                            return Ok(Some(Real(0.0)));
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
                                if count > 0 {
                                    sum / count as f64
                                } else {
                                    0.0
                                }
                            }
                            "ds_grid_get_min" => {
                                if count > 0 {
                                    best_min
                                } else {
                                    0.0
                                }
                            }
                            _ => {
                                if count > 0 {
                                    best_max
                                } else {
                                    0.0
                                }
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
                            return Ok(Some(Real(0.0)));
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
                                if count > 0 {
                                    sum / count as f64
                                } else {
                                    0.0
                                }
                            }
                            "ds_grid_get_disk_min" => {
                                if count > 0 {
                                    best_min
                                } else {
                                    0.0
                                }
                            }
                            _ => {
                                if count > 0 {
                                    best_max
                                } else {
                                    0.0
                                }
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
            "ds_stack_clear" | "ds_stack_size" | "ds_stack_empty" | "ds_stack_push"
            | "ds_stack_pop" | "ds_stack_top" => {
                let stack = self.data.stack(integer(0))?;
                match name {
                    "ds_stack_clear" => {
                        stack.clear();
                        Undefined
                    }
                    "ds_stack_size" => Int(stack.len() as i32),
                    "ds_stack_empty" => Bool(stack.is_empty()),
                    "ds_stack_push" => {
                        stack.extend(args.iter().skip(1).cloned());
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
            "ds_queue_clear" | "ds_queue_size" | "ds_queue_empty" | "ds_queue_enqueue"
            | "ds_queue_dequeue" | "ds_queue_head" | "ds_queue_tail" => {
                let queue = self.data.queue(integer(0))?;
                match name {
                    "ds_queue_clear" => {
                        queue.clear();
                        Undefined
                    }
                    "ds_queue_size" => Int(queue.len() as i32),
                    "ds_queue_empty" => Bool(queue.is_empty()),
                    "ds_queue_enqueue" => {
                        queue.extend(args.iter().skip(1).cloned());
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
                if let (Some(src), Some(dst)) = (
                    self.world.read_path(&text(0)),
                    self.world.file_path(&text(1)),
                ) {
                    let _ = crate::vfs::copy(src, dst);
                }
                Undefined
            }
            "file_rename" => {
                if let (Some(src), Some(dst)) = (
                    self.world.read_path(&text(0)),
                    self.world.file_path(&text(1)),
                ) {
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
                self.world.audio.set_group_gain(integer(0), num(1), num(2));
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
            "environment_get_variable" => {
                Text(Arc::from(std::env::var(text(0)).unwrap_or_default()))
            }
            "game_restart" => {
                self.world.restart_requested = true;
                Undefined
            }
            "gamepad_set_vibration" => {
                self.world.pads.set_vibration(integer(0), num(1), num(2));
                Undefined
            }
            "gamepad_set_color" | "gamepad_set_colour" => {
                self.world.pads.set_color(integer(0), integer(1) as u32);
                Undefined
            }
            "show_message"
            | "debug_event"
            | "gc_collect"
            | "gc_enable"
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
                Int(if diff.abs() < 1e-6 {
                    0
                } else if diff < 0.0 {
                    -1
                } else {
                    1
                })
            }
            "date_compare_date" => {
                let a = num(0).floor();
                let b = num(1).floor();
                Int(if a < b {
                    -1
                } else if a > b {
                    1
                } else {
                    0
                })
            }
            "date_compare_time" => {
                let a = num(0).rem_euclid(1.0);
                let b = num(1).rem_euclid(1.0);
                Int(if (a - b).abs() < 1e-6 {
                    0
                } else if a < b {
                    -1
                } else {
                    1
                })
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
                Text(Arc::from(format!(
                    "{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}"
                )))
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
                self.world
                    .render
                    .part_systems
                    .insert(id, ParticleSystem::default());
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
                self.world
                    .render
                    .part_types
                    .insert(id, ParticleType::default());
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
            "path_get_length" => Real(
                self.world
                    .assets
                    .paths
                    .get(integer(0) as usize)
                    .and_then(Option::as_ref)
                    .map(|p| p.length())
                    .unwrap_or(0.0),
            ),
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
                Real(
                    self.world
                        .assets
                        .paths
                        .get(integer(0) as usize)
                        .and_then(Option::as_ref)
                        .and_then(|p| p.points.get(integer(1) as usize))
                        .map(|pt| pt[idx])
                        .unwrap_or(0.0),
                )
            }
            "path_get_closed" => Bool(
                self.world
                    .assets
                    .paths
                    .get(integer(0) as usize)
                    .and_then(Option::as_ref)
                    .is_some_and(|p| p.closed),
            ),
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
            _ => return Ok(None),
        };
        Ok(Some(ret))
    }
}
