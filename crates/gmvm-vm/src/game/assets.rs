use super::*;

#[derive(Clone, Debug)]
pub struct PathAsset {
    pub name: Arc<str>,
    pub smooth: bool,
    pub closed: bool,
    pub precision: i32,
    pub points: Vec<[f64; 3]>, // [x, y, speed]
}

impl PathAsset {
    /// Returns the polyline vertices for this path, subdividing into GameMaker's
    /// quadratic B-spline curve when `self.smooth` is enabled.
    pub fn resolved_points(&self) -> Vec<[f64; 3]> {
        let n = self.points.len();
        if !self.smooth || n < 3 {
            return self.points.clone();
        }
        let steps = 1usize << self.precision.clamp(1, 6);
        let mid = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] {
            [
                (a[0] + b[0]) * 0.5,
                (a[1] + b[1]) * 0.5,
                (a[2] + b[2]) * 0.5,
            ]
        };
        let quad = |a: [f64; 3], ctrl: [f64; 3], c: [f64; 3], t: f64| -> [f64; 3] {
            let u = 1.0 - t;
            let w0 = u * u;
            let w1 = 2.0 * u * t;
            let w2 = t * t;
            [
                w0 * a[0] + w1 * ctrl[0] + w2 * c[0],
                w0 * a[1] + w1 * ctrl[1] + w2 * c[1],
                w0 * a[2] + w1 * ctrl[2] + w2 * c[2],
            ]
        };
        let mut out = Vec::with_capacity(n * steps + 2);
        if self.closed {
            for i in 0..n {
                let prev = self.points[(i + n - 1) % n];
                let curr = self.points[i];
                let next = self.points[(i + 1) % n];
                let a = mid(prev, curr);
                let c = mid(curr, next);
                for s in 0..steps {
                    out.push(quad(a, curr, c, s as f64 / steps as f64));
                }
            }
        } else {
            out.push(self.points[0]);
            for i in 1..(n - 1) {
                let a = mid(self.points[i - 1], self.points[i]);
                let ctrl = self.points[i];
                let c = mid(self.points[i], self.points[i + 1]);
                for s in 0..=steps {
                    if i > 1 && s == 0 {
                        continue;
                    }
                    out.push(quad(a, ctrl, c, s as f64 / steps as f64));
                }
            }
            out.push(self.points[n - 1]);
        }
        out
    }

    pub(super) fn polyline_length(pts: &[[f64; 3]], closed: bool) -> f64 {
        if pts.len() < 2 {
            return 0.0;
        }
        let mut total = 0.0;
        for w in pts.windows(2) {
            total += (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        }
        if closed {
            let a = pts[pts.len() - 1];
            let b = pts[0];
            total += (b[0] - a[0]).hypot(b[1] - a[1]);
        }
        total
    }

    pub fn length(&self) -> f64 {
        let pts = self.resolved_points();
        Self::polyline_length(&pts, self.closed)
    }

    pub fn sample(&self, pos: f64) -> [f64; 2] {
        let pts = self.resolved_points();
        if pts.is_empty() {
            return [0.0, 0.0];
        }
        if pts.len() == 1 {
            return [pts[0][0], pts[0][1]];
        }
        let total = Self::polyline_length(&pts, self.closed);
        if total <= 0.0 {
            return [pts[0][0], pts[0][1]];
        }
        let target = pos.clamp(0.0, 1.0) * total;
        let mut acc = 0.0;
        let seg_count = if self.closed {
            pts.len()
        } else {
            pts.len() - 1
        };
        for i in 0..seg_count {
            let a = pts[i];
            let b = pts[(i + 1) % pts.len()];
            let seg = (b[0] - a[0]).hypot(b[1] - a[1]);
            if acc + seg >= target && seg > 0.0 {
                let t = (target - acc) / seg;
                return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            }
            acc += seg;
        }
        let last = if self.closed {
            pts[0]
        } else {
            pts[pts.len() - 1]
        };
        [last[0], last[1]]
    }

    /// Transforms a sampled path point using the instance's world origin, path anchor,
    /// scale, and orientation (counterclockwise degrees).
    pub fn transform_point(
        point: [f64; 2],
        anchor: [f64; 2],
        origin: [f64; 2],
        scale: f64,
        orientation: f64,
    ) -> [f64; 2] {
        let dx = (point[0] - anchor[0]) * scale;
        let dy = (point[1] - anchor[1]) * scale;
        if orientation == 0.0 {
            [origin[0] + dx, origin[1] + dy]
        } else {
            let rad = -orientation.to_radians();
            let (s, c) = rad.sin_cos();
            [origin[0] + dx * c - dy * s, origin[1] + dx * s + dy * c]
        }
    }
}

#[derive(Clone, Debug)]
pub struct AnimCurvePoint {
    pub x: f64,
    pub y: f64,
    pub bezier_x0: f64,
    pub bezier_y0: f64,
    pub bezier_x1: f64,
    pub bezier_y1: f64,
}

#[derive(Clone, Debug)]
pub struct AnimCurveChannel {
    pub name: Arc<str>,
    pub curve_type: u32, // 0 = linear, 1 = smooth (Catmull-Rom), 2 = bezier
    pub iterations: u32,
    pub points: Vec<AnimCurvePoint>,
}

impl AnimCurveChannel {
    pub fn evaluate(&self, pos: f64) -> f64 {
        let pts = &self.points;
        if pts.is_empty() {
            return 0.0;
        }
        if pts.len() == 1 {
            return pts[0].y;
        }
        let lo = pts[0].x;
        let hi = pts[pts.len() - 1].x;
        if !pos.is_finite() || !lo.is_finite() || !hi.is_finite() || lo >= hi {
            return pts[0].y;
        }
        let x = pos.clamp(lo, hi);
        if x <= pts[0].x {
            return pts[0].y;
        }
        if x >= pts[pts.len() - 1].x {
            return pts[pts.len() - 1].y;
        }
        let mut idx = 0;
        for i in 0..pts.len() - 1 {
            if x >= pts[i].x && x <= pts[i + 1].x {
                idx = i;
                break;
            }
        }
        let p0 = &pts[idx];
        let p1 = &pts[idx + 1];
        let span = p1.x - p0.x;
        if span <= 1e-12 {
            return p0.y;
        }
        match self.curve_type {
            2 => {
                // Cubic Bezier segment with control points P0, P1=P0+out, P2=P1+in, P3=P1
                let x0 = p0.x;
                let y0 = p0.y;
                let x1 = p0.x + p0.bezier_x1;
                let y1 = p0.y + p0.bezier_y1;
                let x2 = p1.x + p1.bezier_x0;
                let y2 = p1.y + p1.bezier_y0;
                let x3 = p1.x;
                let y3 = p1.y;
                let bez = |t: f64, a: f64, b: f64, c: f64, d: f64| {
                    let u = 1.0 - t;
                    u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                };
                // Binary search for t where bez_x(t) == x
                let mut lo = 0.0_f64;
                let mut hi = 1.0_f64;
                let mut t = (x - x0) / span;
                for _ in 0..24 {
                    let bx = bez(t, x0, x1, x2, x3);
                    if (bx - x).abs() < 1e-7 {
                        break;
                    }
                    if bx < x {
                        lo = t;
                    } else {
                        hi = t;
                    }
                    t = 0.5 * (lo + hi);
                }
                bez(t, y0, y1, y2, y3)
            }
            1 => {
                // Smooth Catmull-Rom spline
                let t = (x - p0.x) / span;
                let ym1 = if idx > 0 { pts[idx - 1].y } else { p0.y };
                let y0 = p0.y;
                let y1 = p1.y;
                let y2 = if idx + 2 < pts.len() {
                    pts[idx + 2].y
                } else {
                    p1.y
                };
                let t2 = t * t;
                let t3 = t2 * t;
                0.5 * ((2.0 * y0)
                    + (-ym1 + y1) * t
                    + (2.0 * ym1 - 5.0 * y0 + 4.0 * y1 - y2) * t2
                    + (-ym1 + 3.0 * y0 - 3.0 * y1 + y2) * t3)
            }
            _ => {
                let t = (x - p0.x) / span;
                p0.y + (p1.y - p0.y) * t
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct AnimCurve {
    pub name: Arc<str>,
    pub channels: Vec<AnimCurveChannel>,
}

#[derive(Default)]
pub struct GameAssets {
    pub objects: Vec<Object>,
    pub rooms: Vec<Room>,
    pub paths: Vec<Option<PathAsset>>,
    pub anim_curves: Vec<Option<AnimCurve>>,
    pub graphics: Graphics,
    pub names: FxHashMap<Arc<str>, i32>,
    pub asset_types: FxHashMap<Arc<str>, i32>,
    pub shader_names: Vec<Arc<str>>,
    pub shader_sources: Vec<crate::shader_transpiler::RawShaderSource>,
    pub sequences: Vec<crate::sequences::SequenceAsset>,
    pub timeline_names: Vec<Arc<str>>,
    pub background_names: Vec<Arc<str>>,
    pub script_names: Vec<Arc<str>>,
    /// Map from (event_kind, event_subtype) -> list of object IDs that handle it (including via inheritance).
    pub event_objects: FxHashMap<(u32, u32), Vec<usize>>,
    pub any_collision_events: bool,
}

impl GameAssets {
    pub fn parse(archive: &Archive<'_>, program: &Program) -> Result<Self> {
        let mut names = FxHashMap::default();
        let mut asset_types = FxHashMap::default();
        let mut shader_names = Vec::new();
        let mut shader_sources = Vec::new();
        let mut timeline_names = Vec::new();
        let mut background_names = Vec::new();
        let mut script_names = Vec::new();
        for (tag, kind) in [
            (b"OBJT", 0),
            (b"SPRT", 1),
            (b"SOND", 2),
            (b"ROOM", 3),
            (b"BGND", 4),
            (b"PATH", 5),
            (b"SCPT", 6),
            (b"FONT", 7),
            (b"TMLN", 8),
            (b"SHDR", 9),
        ] {
            for (id, pointer) in archive.list(tag)?.into_iter().enumerate() {
                let name = archive.string(archive.at(tag, pointer)?.pointer()?)?;
                match tag {
                    b"SHDR" => {
                        shader_names.push(name.clone());
                        shader_sources.push(read_shader_source(archive, pointer, &name));
                    }
                    b"TMLN" => timeline_names.push(name.clone()),
                    b"BGND" => background_names.push(name.clone()),
                    b"SCPT" => script_names.push(name.clone()),
                    _ => {}
                }
                let base = if tag == b"SCPT" && !program.info.legacy_scripts() {
                    10_000
                } else {
                    0
                };
                asset_types.insert(name.clone(), kind);
                names.insert(name, base + id as i32);
            }
        }
        let anim_curves = read_anim_curves(archive, &program.info)?;
        for (id, curve) in anim_curves.iter().enumerate() {
            if let Some(curve) = curve {
                asset_types.insert(curve.name.clone(), 12);
                names.insert(curve.name.clone(), id as i32);
            }
        }
        let sequences = crate::sequences::read_sequences(archive)?;
        for (id, seq) in sequences.iter().enumerate() {
            asset_types.insert(seq.name.clone(), 13);
            names.insert(seq.name.clone(), id as i32);
        }
        let mut objects = read_objects(archive, program)?;
        let (event_objects, any_collision_events) = precompute_object_tables(&mut objects);
        Ok(Self {
            objects,
            rooms: read_rooms(archive, &program.info)?,
            paths: read_paths(archive)?,
            anim_curves,
            graphics: Graphics::parse(archive, &program.info)?,
            names,
            asset_types,
            shader_names,
            shader_sources,
            sequences,
            timeline_names,
            background_names,
            script_names,
            event_objects,
            any_collision_events,
        })
    }
}

fn read_shader_source(
    archive: &Archive<'_>,
    pointer: usize,
    name: &str,
) -> crate::shader_transpiler::RawShaderSource {
    let mut src = crate::shader_transpiler::RawShaderSource {
        name: name.to_string(),
        ..Default::default()
    };
    let Ok(mut cur) = archive.at(b"SHDR", pointer) else {
        return src;
    };
    let _name_ptr = cur.pointer();
    if let Ok(kind) = cur.uint() {
        src.kind = kind;
    }
    let read_opt_str = |c: &mut crate::archive::Cursor<'_>| -> String {
        c.pointer()
            .ok()
            .filter(|&p| p != 0)
            .and_then(|p| archive.string(p).ok())
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    src.glsl_es_vertex = read_opt_str(&mut cur);
    src.glsl_es_fragment = read_opt_str(&mut cur);
    src.glsl_vertex = read_opt_str(&mut cur);
    src.glsl_fragment = read_opt_str(&mut cur);
    src
}

fn read_anim_curves(archive: &Archive<'_>, info: &GameInfo) -> Result<Vec<Option<AnimCurve>>> {
    let Some(range) = archive.range(b"ACRV").filter(|r| r.len() > 8) else {
        return Ok(Vec::new());
    };
    let _ = range;
    let mut reader = archive.open(b"ACRV")?;
    let format_ver = reader.uint()?;
    let pointers = reader.pointers()?;
    let has_bezier = format_ver >= 1 && info.version >= [2, 3, 1, 0];
    let mut curves = Vec::with_capacity(pointers.len());
    for ptr in pointers {
        let mut cur = archive.at(b"ACRV", ptr)?;
        let name = archive.string(cur.pointer()?)?;
        let _graph_type = cur.uint()?;
        let ch_count = cur.count(16)?;
        let mut channels = Vec::with_capacity(ch_count);
        for _ in 0..ch_count {
            let ch_name = archive.string(cur.pointer()?)?;
            let curve_type = cur.uint()?;
            let iterations = cur.uint()?;
            let pt_size = if has_bezier { 24 } else { 12 };
            let pt_count = cur.count(pt_size)?;
            let mut points = Vec::with_capacity(pt_count);
            for _ in 0..pt_count {
                let x = cur.single()?;
                let y = cur.single()?;
                let (bx0, by0, bx1, by1) = if has_bezier {
                    (cur.single()?, cur.single()?, cur.single()?, cur.single()?)
                } else {
                    cur.skip(4)?;
                    (0.0, 0.0, 0.0, 0.0)
                };
                points.push(AnimCurvePoint {
                    x,
                    y,
                    bezier_x0: bx0,
                    bezier_y0: by0,
                    bezier_x1: bx1,
                    bezier_y1: by1,
                });
            }
            channels.push(AnimCurveChannel {
                name: ch_name,
                curve_type,
                iterations,
                points,
            });
        }
        curves.push(Some(AnimCurve { name, channels }));
    }
    Ok(curves)
}

pub(super) fn precompute_object_tables(
    objects: &mut [Object],
) -> (FxHashMap<(u32, u32), Vec<usize>>, bool) {
    let count = objects.len();
    let parents: Vec<i32> = objects.iter().map(|o| o.parent).collect();
    // Build ancestor chains
    for idx in 0..count {
        let mut chain = Vec::with_capacity(4);
        let mut cur = idx as i32;
        for _ in 0..count {
            if cur < 0 || cur as usize >= count {
                break;
            }
            if chain.contains(&cur) {
                break;
            }
            chain.push(cur);
            cur = parents[cur as usize];
        }
        objects[idx].ancestors = chain;
    }
    // Build flattened resolved_events, collision_targets, and event_objects
    let mut all_resolved: Vec<FxHashMap<(u32, u32), (usize, Arc<[usize]>)>> =
        Vec::with_capacity(count);
    let mut event_objects: FxHashMap<(u32, u32), Vec<usize>> = FxHashMap::default();
    let mut any_collision = false;
    for idx in 0..count {
        let mut resolved: FxHashMap<(u32, u32), (usize, Arc<[usize]>)> = FxHashMap::default();
        // Walk from furthest ancestor down to self so child overrides parent
        for &anc in objects[idx].ancestors.iter().rev() {
            let anc_usize = anc as usize;
            for (&key, codes) in &objects[anc_usize].events {
                resolved.insert(key, (anc_usize, Arc::from(codes.as_slice())));
            }
        }
        for &key in resolved.keys() {
            event_objects.entry(key).or_default().push(idx);
        }
        all_resolved.push(resolved);
    }
    for (idx, resolved) in all_resolved.into_iter().enumerate() {
        let has_draw = resolved.contains_key(&(8, 0));
        let mut col_targets: Vec<u32> = resolved
            .keys()
            .filter_map(|&(k, s)| (k == 4).then_some(s))
            .collect();
        col_targets.sort_unstable();
        if !col_targets.is_empty() {
            any_collision = true;
        }
        objects[idx].has_draw_event = has_draw;
        objects[idx].collision_targets = col_targets;
        objects[idx].resolved_events = resolved;
    }
    (event_objects, any_collision)
}

fn read_paths(archive: &Archive<'_>) -> Result<Vec<Option<PathAsset>>> {
    let mut paths = Vec::new();
    for pointer in archive.list(b"PATH")? {
        let mut reader = archive.at(b"PATH", pointer)?;
        let name = archive.string(reader.pointer()?)?;
        let smooth = reader.uint()? != 0;
        let closed = reader.uint()? != 0;
        let precision = reader.int()?;
        let count = reader.count(12)?;
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            points.push([reader.single()?, reader.single()?, reader.single()?]);
        }
        paths.push(Some(PathAsset {
            name,
            smooth,
            closed,
            precision,
            points,
        }));
    }
    Ok(paths)
}

fn read_objects(archive: &Archive<'_>, program: &Program) -> Result<Vec<Object>> {
    let pointers = archive.list(b"OBJT")?;
    let mut objects = Vec::with_capacity(pointers.len());
    for pointer in pointers {
        let mut reader = archive.at(b"OBJT", pointer)?;
        let name = archive.string(reader.pointer()?)?;
        let sprite = reader.int()?;
        let visible = reader.int()? != 0;
        if program.info.version >= [2022, 5, 0, 0] {
            reader.skip(4)?;
        }
        let solid = reader.int()? != 0;
        let depth = reader.int()?;
        let persistent = reader.int()? != 0;
        let parent = reader.int()?;
        let mask = reader.int()?;
        reader.skip(32)?;
        let vertices = reader.uint()? as usize;
        reader.skip(12)?;
        if vertices > reader.remaining() / 8 {
            return Err(Error::new(format!(
                "invalid physics vertex count for {name}"
            )));
        }
        reader.skip(vertices * 8)?;
        let mut events = FxHashMap::default();
        for (kind, list) in reader.pointers()?.into_iter().enumerate() {
            if list == 0 {
                continue;
            }
            for pointer in archive.at(b"OBJT", list)?.pointers()? {
                let mut event = archive.at(b"OBJT", pointer)?;
                let subtype = event.uint()?;
                let mut codes = Vec::new();
                for pointer in event.pointers()? {
                    let mut action = archive.at(b"OBJT", pointer)?;
                    action.skip(32)?;
                    if let Some(code) = code_index(action.int()?) {
                        if code >= program.codes.len() {
                            return Err(Error::new(format!(
                                "invalid event code {code} for {name}"
                            )));
                        }
                        codes.push(code);
                    }
                }
                events.insert((kind as u32, subtype), codes);
            }
        }
        objects.push(Object {
            name,
            sprite,
            mask,
            depth,
            parent,
            visible,
            solid,
            persistent,
            events,
            ancestors: Vec::new(),
            resolved_events: FxHashMap::default(),
            collision_targets: Vec::new(),
            has_draw_event: false,
        });
    }
    Ok(objects)
}

fn read_rooms(archive: &Archive<'_>, info: &GameInfo) -> Result<Vec<Room>> {
    let pointers = archive.list(b"ROOM")?;
    let mut rooms = Vec::with_capacity(pointers.len());
    for pointer in pointers {
        let mut reader = archive.at(b"ROOM", pointer)?;
        let name = archive.string(reader.pointer()?)?;
        reader.skip(4)?;
        let width = reader.uint()?;
        let height = reader.uint()?;
        let speed = reader.uint()?;
        let persistent = reader.int()? != 0;
        let color = Color(reader.uint()?);
        let clear = reader.int()? != 0;
        let creation = code_index(reader.int()?);
        let flags = reader.uint()?;
        let backgrounds = reader.pointer()?;
        let view_pointer = reader.pointer()?;
        let instances = reader.pointer()?;
        let tiles = reader.pointer()?;
        if info.version >= [2024, 13, 0, 0] {
            reader.skip(4)?;
        }
        reader.skip(32)?;
        let layers = if info.version[0] >= 2 {
            reader.pointer()?
        } else {
            0
        };
        let mut placements = Vec::new();
        if instances != 0 {
            let pointers = archive.at(b"ROOM", instances)?.pointers()?;
            placements.reserve(pointers.len());
            for (index, &pointer) in pointers.iter().enumerate() {
                let mut instance = archive.at(b"ROOM", pointer)?;
                let position = [f64::from(instance.int()?), f64::from(instance.int()?)];
                let obj = instance.int()?;
                let id = instance.int()?;
                let creation = code_index(instance.int()?);
                let scale = [instance.single()?, instance.single()?];
                let base_size = if info.bytecode >= 16 { 40 } else { 36 };
                let extended = pointers
                    .get(index + 1)
                    .and_then(|next| next.checked_sub(pointer))
                    .map(|size| size == base_size + 8)
                    .unwrap_or(info.version >= [2, 2, 2, 302]);
                let (image_speed, image_index) = if extended {
                    (instance.single()?, f64::from(instance.int()?))
                } else {
                    (1.0, 0.0)
                };
                let color = instance.uint()?;
                let rotation = instance.single()?;
                let pre_create = if info.bytecode >= 16 {
                    code_index(instance.int()?)
                } else {
                    None
                };
                placements.push(Placement {
                    obj,
                    id,
                    position,
                    scale,
                    rotation,
                    color,
                    image_index,
                    image_speed,
                    pre_create,
                    creation,
                    depth: None,
                    layer: None,
                });
            }
        }
        let layers = Layer::read(archive, info, layers, backgrounds, tiles)?;
        let mut memberships = FxHashMap::default();
        for layer in &layers {
            if let LayerData::Instances(instances) = &layer.data {
                for &id in instances {
                    memberships.insert(id, (layer.id, layer.depth));
                }
            }
        }
        for placement in &mut placements {
            if let Some(&(id, depth)) = memberships.get(&placement.id) {
                placement.depth = Some(depth);
                placement.layer = Some(id);
            }
        }
        let mut views = Vec::new();
        if view_pointer != 0 {
            for pointer in archive.at(b"ROOM", view_pointer)?.pointers()? {
                let mut view = archive.at(b"ROOM", pointer)?;
                let visible = view.int()? != 0;
                let x = view.int()?;
                let y = view.int()?;
                let width = view.int()?;
                let height = view.int()?;
                let port_x = view.int()?;
                let port_y = view.int()?;
                let port_width = view.int()?;
                let port_height = view.int()?;
                let border = [view.int()?, view.int()?];
                let speed = [view.int()?, view.int()?];
                let target = view.int()?;
                views.push(View {
                    visible,
                    x,
                    y,
                    width,
                    height,
                    port_x,
                    port_y,
                    port_width,
                    port_height,
                    border,
                    speed,
                    target,
                });
            }
        }
        rooms.push(Room {
            name,
            width,
            height,
            speed,
            color,
            clear,
            preserve_display: flags & 4 != 0,
            persistent,
            creation,
            placements,
            layers,
            views_enabled: flags & 1 != 0,
            views,
        });
    }
    Ok(rooms)
}

pub(super) fn code_index(id: i32) -> Option<usize> {
    usize::try_from(id).ok()
}
