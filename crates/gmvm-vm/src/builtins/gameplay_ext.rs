use super::helpers::*;
use super::*;

impl Vm {
    pub(super) fn call_gameplay_ext(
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
                if let (Some(pts), Some(Some(dst))) = (
                    src_pts,
                    self.world.assets.paths.get_mut(integer(0) as usize),
                ) {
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
                        let min = p
                            .points
                            .iter()
                            .map(|pt| pt[axis])
                            .fold(f64::INFINITY, f64::min);
                        let max = p
                            .points
                            .iter()
                            .map(|pt| pt[axis])
                            .fold(f64::NEG_INFINITY, f64::max);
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
                        let cx =
                            p.points.iter().map(|pt| pt[0]).sum::<f64>() / p.points.len() as f64;
                        let cy =
                            p.points.iter().map(|pt| pt[1]).sum::<f64>() / p.points.len() as f64;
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
                        let cx =
                            p.points.iter().map(|pt| pt[0]).sum::<f64>() / p.points.len() as f64;
                        let cy =
                            p.points.iter().map(|pt| pt[1]).sum::<f64>() / p.points.len() as f64;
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
                Real(if best.is_finite() {
                    best
                } else {
                    1_000_000_000.0
                })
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
                                self.world.instance_collision_list(
                                    i,
                                    [num(0), num(1)],
                                    selector,
                                    false,
                                )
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
                for arg in args.iter().cloned() {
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
                for arg in args.iter().cloned() {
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
                    let pairs: Vec<(Arc<str>, Value)> = fields
                        .borrow()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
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
                let slice = if off <= end {
                    &buf.bytes[off..end]
                } else {
                    &[]
                };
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
                let slice = if off <= end {
                    &buf.bytes[off..end]
                } else {
                    &[]
                };
                Long(i64::from(crc32_ieee(slice)))
            }
            "buffer_md5" => {
                let off = integer(1).max(0) as usize;
                let size = integer(2).max(0) as usize;
                let buf = self.buffers.get(integer(0))?;
                let end = (off + size).min(buf.bytes.len());
                let slice = if off <= end {
                    &buf.bytes[off..end]
                } else {
                    &[]
                };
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
                let slice = if off <= end {
                    &buf.bytes[off..end]
                } else {
                    &[]
                };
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
                            let _ = self
                                .buffers
                                .get(integer(0))?
                                .copy_in(dst_off, &data[src_off..end]);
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
                        return Ok(Some(Int(1)));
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
            "texturegroup_load"
            | "texturegroup_unload"
            | "texturegroup_set_mode"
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
                    map.insert(
                        Arc::from("frame_speed"),
                        Real(speed.map(|(s, _)| s).unwrap_or(1.0)),
                    );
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
                map.insert(
                    Arc::from("size"),
                    Real(self.world.assets.graphics.font_height(integer(0))),
                );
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
                Value::Struct(f) => f
                    .borrow()
                    .get(text(1).as_str())
                    .cloned()
                    .unwrap_or(Real(0.0)),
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
                    f.borrow_mut()
                        .insert(Arc::from("single_layer"), Bool(yes(1)));
                }
                Undefined
            }
            "fx_get_single_layer" => match get(0) {
                Value::Struct(f) => Bool(f.borrow().get("single_layer").is_some_and(Value::truth)),
                _ => Bool(false),
            },
            "layer_set_fx" => {
                let selector = get(0);
                let fx = get(1);
                if let Some(layer) = self.world.layers.iter_mut().find(|l| match &selector {
                    Text(name) => name == &l.name,
                    other => other.id() == l.id,
                }) {
                    layer.fx = if matches!(fx, Undefined) {
                        None
                    } else {
                        Some(fx)
                    };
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
                map.insert(
                    Arc::from("name"),
                    Text(Arc::from(format!("runtime_seq_{id}"))),
                );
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
                let elem_id = if args.len() >= 2 {
                    integer(1)
                } else {
                    integer(0)
                };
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
            "layer_sequence_get_headdir" => Int(self
                .world
                .layer_sequences
                .get(&integer(0))
                .map(|i| i.head_direction)
                .unwrap_or(1)),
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
            "layer_sequence_get_sequence" => Int(self
                .world
                .layer_sequences
                .get(&integer(0))
                .map(|i| i.sequence_id)
                .unwrap_or(-1)),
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
            "time_source_get_time_remaining" => Real(
                self.time_sources
                    .get(&integer(0))
                    .map(|ts| ts.remaining.max(0.0))
                    .unwrap_or(0.0),
            ),
            "time_source_get_period" => Real(
                self.time_sources
                    .get(&integer(0))
                    .map(|ts| ts.period)
                    .unwrap_or(0.0),
            ),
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
            "audio_effect_create" => crate::game::make_audio_effect_struct(integer(0), args.get(1)),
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
                            let iterations =
                                b.get("iterations").map(Value::id).unwrap_or(16) as u32;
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
                let found = self.data.mp_grid_ref(grid_id)?.find_path(
                    num(2),
                    num(3),
                    num(4),
                    num(5),
                    yes(6),
                );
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
                    num(0),
                    num(1),
                    num(2),
                    num(3),
                    num(4),
                    num(5),
                    num(6),
                    num(7),
                    num(8),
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
                    num(0),
                    num(1),
                    num(2),
                    num(3),
                    num(4),
                    num(5),
                    num(6),
                    num(7),
                    num(8),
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
                let view =
                    build_lookat_9(cx, cy, -16000.0, cx, cy, 0.0, rad.sin(), -rad.cos(), 0.0);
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
                let proj = build_perspective_fov_matrix(
                    60.0,
                    (w / h.max(1.0)).abs().max(1e-4),
                    1.0,
                    32000.0,
                );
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
                self.world.render.matrices[2] =
                    build_trs_9(num(0), num(1), num(2), 0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_scaling" => {
                self.world.render.matrices[2] =
                    build_trs_9(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, num(0), num(1), num(2));
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_rotation_x" => {
                self.world.render.matrices[2] =
                    build_trs_9(0.0, 0.0, 0.0, num(0), 0.0, 0.0, 1.0, 1.0, 1.0);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_rotation_y" => {
                self.world.render.matrices[2] =
                    build_trs_9(0.0, 0.0, 0.0, 0.0, num(0), 0.0, 1.0, 1.0, 1.0);
                self.sync_active_canvas_matrices();
                Undefined
            }
            "d3d_transform_set_rotation_z" => {
                self.world.render.matrices[2] =
                    build_trs_9(0.0, 0.0, 0.0, 0.0, 0.0, num(0), 1.0, 1.0, 1.0);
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
                self.world
                    .render
                    .matrix_stack
                    .push(self.world.render.matrices[2]);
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
                    "d3d_vertex_normal_texture" => {
                        ([num(6), num(7)], self.world.color.rgba(self.world.alpha))
                    }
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
                        PrimitiveVertex {
                            position: [x1, y1, z1],
                            uv: [0.0, 0.0],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x2, y2, z1],
                            uv: [hrep, 0.0],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x2, y2, z2],
                            uv: [hrep, vrep],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x1, y1, z1],
                            uv: [0.0, 0.0],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x2, y2, z2],
                            uv: [hrep, vrep],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x1, y1, z2],
                            uv: [0.0, vrep],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                    ]
                } else {
                    vec![
                        PrimitiveVertex {
                            position: [x1, y1, z1],
                            uv: [0.0, 0.0],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x2, y1, z1],
                            uv: [hrep, 0.0],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x2, y2, z2],
                            uv: [hrep, vrep],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x1, y1, z1],
                            uv: [0.0, 0.0],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x2, y2, z2],
                            uv: [hrep, vrep],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
                        PrimitiveVertex {
                            position: [x1, y2, z2],
                            uv: [0.0, vrep],
                            color: c,
                            normal: [0.0, 0.0, 1.0],
                        },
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
                type CubeFace = ([f64; 3], [f64; 3], [f64; 3], [f64; 3], [f64; 3]);
                let faces: [CubeFace; 6] = [
                    (
                        [x1, y1, z2],
                        [x2, y1, z2],
                        [x2, y2, z2],
                        [x1, y2, z2],
                        [0.0, 0.0, 1.0],
                    ),
                    (
                        [x2, y1, z1],
                        [x1, y1, z1],
                        [x1, y2, z1],
                        [x2, y2, z1],
                        [0.0, 0.0, -1.0],
                    ),
                    (
                        [x1, y1, z1],
                        [x2, y1, z1],
                        [x2, y1, z2],
                        [x1, y1, z2],
                        [0.0, -1.0, 0.0],
                    ),
                    (
                        [x2, y2, z1],
                        [x1, y2, z1],
                        [x1, y2, z2],
                        [x2, y2, z2],
                        [0.0, 1.0, 0.0],
                    ),
                    (
                        [x1, y2, z1],
                        [x1, y1, z1],
                        [x1, y1, z2],
                        [x1, y2, z2],
                        [-1.0, 0.0, 0.0],
                    ),
                    (
                        [x2, y1, z1],
                        [x2, y2, z1],
                        [x2, y2, z2],
                        [x2, y1, z2],
                        [1.0, 0.0, 0.0],
                    ),
                ];
                for (a, b, d, e, n) in faces {
                    verts.push(PrimitiveVertex {
                        position: a,
                        uv: [0.0, 0.0],
                        color: c,
                        normal: n,
                    });
                    verts.push(PrimitiveVertex {
                        position: b,
                        uv: [hrep, 0.0],
                        color: c,
                        normal: n,
                    });
                    verts.push(PrimitiveVertex {
                        position: d,
                        uv: [hrep, vrep],
                        color: c,
                        normal: n,
                    });
                    verts.push(PrimitiveVertex {
                        position: a,
                        uv: [0.0, 0.0],
                        color: c,
                        normal: n,
                    });
                    verts.push(PrimitiveVertex {
                        position: d,
                        uv: [hrep, vrep],
                        color: c,
                        normal: n,
                    });
                    verts.push(PrimitiveVertex {
                        position: e,
                        uv: [0.0, vrep],
                        color: c,
                        normal: n,
                    });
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

            _ => return Ok(None),
        };
        Ok(Some(ret))
    }
}
