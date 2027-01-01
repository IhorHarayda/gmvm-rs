use crate::archive::Archive;
use crate::graphics::{Canvas, Color, Graphics, SpriteDraw};
use crate::program::{BuiltinVar, GameInfo, InstField};
use crate::raster::Projection;
use crate::render_state::{Camera, PrimitiveVertex, RenderState, TextureRef, default_sprite_draw};
use crate::room_layers::{ELEMENT_ID_BASE, Layer, LayerData};
use crate::value::{Array, FxHashMap, FxHashSet, Variables};
use crate::vm::{Context, INSTANCE_BASE, Receiver};
use crate::{Error, Program, Result, Value, Vm};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

const MAX_INSTANCES: usize = 100_000;

#[derive(Debug)]
pub(crate) struct Object {
    pub name: Arc<str>,
    pub sprite: i32,
    pub mask: i32,
    pub depth: i32,
    pub parent: i32,
    pub visible: bool,
    pub solid: bool,
    pub persistent: bool,
    pub(crate) events: FxHashMap<(u32, u32), Vec<usize>>,
    pub ancestors: Vec<i32>,
    pub resolved_events: FxHashMap<(u32, u32), (usize, Arc<[usize]>)>,
    pub collision_targets: Vec<u32>,
    pub has_draw_event: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Placement {
    pub(crate) obj: i32,
    pub(crate) id: i32,
    pub(crate) position: [f64; 2],
    pub(crate) scale: [f64; 2],
    pub(crate) rotation: f64,
    pub(crate) color: u32,
    pub(crate) image_index: f64,
    pub(crate) image_speed: f64,
    pub(crate) pre_create: Option<usize>,
    pub(crate) creation: Option<usize>,
    pub(crate) depth: Option<i32>,
    pub(crate) layer: Option<i32>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct View {
    pub(crate) visible: bool,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) port_x: i32,
    pub(crate) port_y: i32,
    pub(crate) port_width: i32,
    pub(crate) port_height: i32,
    pub(crate) border: [i32; 2],
    pub(crate) speed: [i32; 2],
    pub(crate) target: i32,
}

struct ActiveView {
    index: usize,
    rect: [f64; 4],
    port: [f64; 4],
    angle: f64,
}

#[derive(Clone)]
pub(crate) struct Room {
    pub name: Arc<str>,
    pub width: u32,
    pub height: u32,
    pub(crate) speed: u32,
    pub color: Color,
    pub(crate) clear: bool,
    pub(crate) preserve_display: bool,
    pub persistent: bool,
    pub(crate) creation: Option<usize>,
    pub(crate) placements: Vec<Placement>,
    pub(crate) layers: Vec<Layer>,
    pub(crate) views_enabled: bool,
    pub(crate) views: Vec<View>,
}

#[derive(Clone, Debug)]
pub(crate) struct PathAsset {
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
            [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5]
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

    fn polyline_length(pts: &[[f64; 3]], closed: bool) -> f64 {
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
        let seg_count = if self.closed { pts.len() } else { pts.len() - 1 };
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
        let last = if self.closed { pts[0] } else { pts[pts.len() - 1] };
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
pub(crate) struct AnimCurvePoint {
    pub x: f64,
    pub y: f64,
    pub bezier_x0: f64,
    pub bezier_y0: f64,
    pub bezier_x1: f64,
    pub bezier_y1: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct AnimCurveChannel {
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
pub(crate) struct AnimCurve {
    pub name: Arc<str>,
    pub channels: Vec<AnimCurveChannel>,
}

#[derive(Default)]
pub(crate) struct GameAssets {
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
    pub(crate) fn parse(archive: &Archive<'_>, program: &Program) -> Result<Self> {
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
        curves.push(Some(AnimCurve {
            name,
            channels,
        }));
    }
    Ok(curves)
}

fn precompute_object_tables(objects: &mut [Object]) -> (FxHashMap<(u32, u32), Vec<usize>>, bool) {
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

fn code_index(id: i32) -> Option<usize> {
    usize::try_from(id).ok()
}

pub(crate) struct Instance {
    pub object: i32,
    pub x: f64,
    pub y: f64,
    pub xstart: f64,
    pub ystart: f64,
    pub xprevious: f64,
    pub yprevious: f64,
    pub hspeed: f64,
    pub vspeed: f64,
    pub speed: f64,
    pub direction: f64,
    pub friction: f64,
    pub gravity: f64,
    pub gravity_direction: f64,
    pub sprite_index: i32,
    pub mask_index: i32,
    pub image_index: f64,
    pub image_speed: f64,
    pub image_xscale: f64,
    pub image_yscale: f64,
    pub image_angle: f64,
    pub image_alpha: f64,
    pub image_blend: u32,
    pub depth: f64,
    pub depth_order: u64,
    pub layer: i32,
    pub visible: bool,
    pub solid: bool,
    pub persistent: bool,
    pub path_index: i32,
    pub path_position: f64,
    pub path_positionprevious: f64,
    pub path_speed: f64,
    pub path_scale: f64,
    pub path_orientation: f64,
    pub path_endaction: i32,
    pub path_origin: [f64; 2],
    pub path_anchor: [f64; 2],
    pub timeline_index: i32,
    pub timeline_position: f64,
    pub timeline_speed: f64,
    pub timeline_running: bool,
    pub timeline_loop: bool,
    pub alarm: [i32; 12],
    pub alarm_array: Option<Array>,
    pub vars: Variables,
}

impl Instance {
    pub fn ensure_alarm_array(&mut self) -> Array {
        if let Some(arr) = &self.alarm_array {
            return arr.clone();
        }
        let arr = std::rc::Rc::new(std::cell::RefCell::new(
            self.alarm.iter().map(|&v| Value::Int(v)).collect(),
        ));
        self.alarm_array = Some(arr.clone());
        arr
    }

    #[inline]
    pub fn get_alarm(&self, index: usize) -> i32 {
        if let Some(arr) = &self.alarm_array {
            arr.borrow().get(index).map(Value::id).unwrap_or(-1)
        } else {
            self.alarm.get(index).copied().unwrap_or(-1)
        }
    }

    #[inline]
    pub fn set_alarm(&mut self, index: usize, value: i32) {
        if let Some(arr) = &self.alarm_array {
            let mut arr = arr.borrow_mut();
            if index >= arr.len() {
                arr.resize(index + 1, Value::Int(-1));
            }
            arr[index] = Value::Int(value);
        } else if index < 12 {
            self.alarm[index] = value;
        } else {
            let arr = self.ensure_alarm_array();
            let mut arr = arr.borrow_mut();
            arr.resize(index + 1, Value::Int(-1));
            arr[index] = Value::Int(value);
        }
    }

    pub fn clone_for_copy(&self) -> Self {
        let alarm = if let Some(arr) = &self.alarm_array {
            let borrowed = arr.borrow();
            std::array::from_fn(|i| borrowed.get(i).map(Value::id).unwrap_or(-1))
        } else {
            self.alarm
        };
        Self {
            object: self.object,
            x: self.x,
            y: self.y,
            xstart: self.xstart,
            ystart: self.ystart,
            xprevious: self.xprevious,
            yprevious: self.yprevious,
            hspeed: self.hspeed,
            vspeed: self.vspeed,
            speed: self.speed,
            direction: self.direction,
            friction: self.friction,
            gravity: self.gravity,
            gravity_direction: self.gravity_direction,
            sprite_index: self.sprite_index,
            mask_index: self.mask_index,
            image_index: self.image_index,
            image_speed: self.image_speed,
            image_xscale: self.image_xscale,
            image_yscale: self.image_yscale,
            image_angle: self.image_angle,
            image_alpha: self.image_alpha,
            image_blend: self.image_blend,
            depth: self.depth,
            depth_order: self.depth_order,
            layer: self.layer,
            visible: self.visible,
            solid: self.solid,
            persistent: self.persistent,
            path_index: self.path_index,
            path_position: self.path_position,
            path_positionprevious: self.path_positionprevious,
            path_speed: self.path_speed,
            path_scale: self.path_scale,
            path_orientation: self.path_orientation,
            path_endaction: self.path_endaction,
            path_origin: self.path_origin,
            path_anchor: self.path_anchor,
            timeline_index: self.timeline_index,
            timeline_position: self.timeline_position,
            timeline_speed: self.timeline_speed,
            timeline_running: self.timeline_running,
            timeline_loop: self.timeline_loop,
            alarm,
            alarm_array: None,
            vars: self.vars.clone(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Input {
    pub down: BTreeSet<i32>,
    pub pressed: BTreeSet<i32>,
    pub released: BTreeSet<i32>,
    pub pending_release: BTreeSet<i32>,
    pub last: i32,
    pub last_char: String,
    pub keyboard_string: String,
    pub mouse_pos: [f64; 2],
    pub mouse_down: BTreeSet<i32>,
    pub mouse_pressed: BTreeSet<i32>,
    pub mouse_released: BTreeSet<i32>,
    pub mouse_last_button: i32,
    pub mouse_wheel: i32,
}

impl Input {
    pub fn key(&mut self, code: i32, down: bool) {
        if down {
            self.pending_release.remove(&code);
            if self.down.insert(code) {
                self.pressed.insert(code);
                self.last = code;
                if (32..=126).contains(&code) {
                    let ch = char::from(code as u8);
                    self.last_char.clear();
                    self.last_char.push(ch);
                    if self.keyboard_string.len() < 1024 {
                        self.keyboard_string.push(ch);
                    }
                } else if code == 8 {
                    self.keyboard_string.pop();
                }
            }
        } else if self.pressed.contains(&code) {
            // Keep fast taps (keydown + keyup within one 30 FPS frame) visible to `keyboard_check`
            // for this tick, then release them after the tick completes.
            self.pending_release.insert(code);
        } else if self.down.remove(&code) {
            self.released.insert(code);
        }
    }

    pub fn end_tick(&mut self) {
        self.pressed.clear();
        self.released.clear();
        let pending = std::mem::take(&mut self.pending_release);
        for code in pending {
            if self.down.remove(&code) {
                self.released.insert(code);
            }
        }
        self.mouse_pressed.clear();
        self.mouse_released.clear();
        self.mouse_wheel = 0;
    }

    pub fn clear_key(&mut self, code: i32) {
        if code == 1 {
            self.down.clear();
            self.pressed.clear();
            self.released.clear();
            self.pending_release.clear();
        } else {
            self.down.remove(&code);
            self.pressed.remove(&code);
            self.released.remove(&code);
            self.pending_release.remove(&code);
        }
    }

    pub fn clear_mouse(&mut self, button: i32) {
        if button == -1 {
            self.mouse_down.clear();
            self.mouse_pressed.clear();
            self.mouse_released.clear();
        } else {
            self.mouse_down.remove(&button);
            self.mouse_pressed.remove(&button);
            self.mouse_released.remove(&button);
        }
    }

    pub fn clear_all(&mut self) {
        self.down.clear();
        self.pressed.clear();
        self.released.clear();
        self.pending_release.clear();
        self.mouse_down.clear();
        self.mouse_pressed.clear();
        self.mouse_released.clear();
        self.mouse_wheel = 0;
    }

    pub fn mouse_button(&mut self, button: i32, down: bool) {
        if down {
            if self.mouse_down.insert(button) {
                self.mouse_pressed.insert(button);
                self.mouse_last_button = button;
            }
        } else if self.mouse_down.remove(&button) {
            self.mouse_released.insert(button);
        }
    }

    pub fn check_mouse(&self, button: i32, edge: i32) -> bool {
        let set = match edge {
            1 => &self.mouse_pressed,
            -1 => &self.mouse_released,
            _ => &self.mouse_down,
        };
        match button {
            0 => set.is_empty(),
            -1 => !set.is_empty(),
            b => set.contains(&b),
        }
    }

    pub fn check(&self, code: i32, kind: u32) -> bool {
        let keys = match kind {
            9 => &self.pressed,
            10 => &self.released,
            _ => &self.down,
        };
        match code {
            0 => keys.is_empty(),
            1 => !keys.is_empty(),
            code => keys.contains(&code),
        }
    }
}

struct GameChange {
    archive: PathBuf,
    parameters: Vec<String>,
}

pub(crate) struct SavedRoomState {
    pub instances: Vec<(i32, Instance, bool)>,
    pub layers: Vec<Layer>,
    pub view_cameras: Vec<(usize, Camera)>,
    pub view_vars: Vec<(&'static str, Value)>,
}

pub(crate) struct World {
    pub assets: GameAssets,
    pub instances: FxHashMap<i32, Instance>,
    pub order: Vec<i32>,
    pub active_count: usize,
    pub object_counts: Vec<u32>,
    pub ancestor_counts: Vec<u32>,
    pub object_instances: Vec<Vec<i32>>,
    next_id: i32,
    next_depth_order: u64,
    pub room: i32,
    pub layers: Vec<Layer>,
    pub next_element_id: i32,
    pub target_room: i32,
    pub next_room: Option<i32>,
    pub restart_requested: bool,
    pub ended: bool,
    pub ticks: u64,
    pub fps: f64,
    pub delta_time_us: Option<f64>,
    pub input: Input,
    pub pads: crate::gamepad::Gamepads,
    pub launch_args: Vec<String>,
    pub variables: Variables,
    pub canvas: Option<Canvas>,
    pub presented: Option<Canvas>,
    drawing_to_window: bool,
    pub render: RenderState,
    pub audio: crate::audio::Audio,
    pub color: Color,
    pub text_style: crate::fonts::TextStyle,
    pub alpha: f64,
    pub circle_precision: i32,
    pub gui_size: Option<[i32; 2]>,
    pub gui_transform: [f64; 4],
    pub root: PathBuf,
    pub(crate) bundle_root: PathBuf,
    pub save_root: PathBuf,
    pub(crate) save_root_explicit: bool,
    pub target_os: i32,
    pub score: f64,
    pub lives: f64,
    pub health: f64,
    pub async_load: i32,
    destroying: FxHashSet<i32>,
    pub pending_destroy: FxHashSet<i32>,
    pub destroyed_instances: FxHashSet<i32>,
    pub deactivated: FxHashSet<i32>,
    pub method_bound_instances: FxHashSet<i32>,
    pub detached_instances: FxHashMap<i32, crate::value::Struct>,
    pub persistent_rooms: FxHashMap<i32, SavedRoomState>,
    pending_game: Option<GameChange>,
    pub runtime_sequences: std::collections::BTreeMap<i32, crate::sequences::SequenceAsset>,
    pub next_sequence_id: i32,
    pub layer_sequences: std::collections::BTreeMap<i32, crate::sequences::LayerSequenceInstance>,
    pub next_sequence_elem: i32,
    pub audio_buses: std::collections::BTreeMap<i32, Value>,
    pub next_audio_bus: i32,
    pub game_generation: u64,
    #[cfg(feature = "gpu")]
    pub gpu_shader_exec: Option<crate::gpu::GpuShaderExecutor>,
    #[cfg(feature = "gpu")]
    pub gpu_shader_init_attempted: bool,
    #[cfg(feature = "gpu")]
    pub force_gpu_shaders: bool,
}

impl Default for World {
    fn default() -> Self {
        Self {
            assets: GameAssets::default(),
            instances: FxHashMap::default(),
            order: Vec::new(),
            active_count: 0,
            object_counts: Vec::new(),
            ancestor_counts: Vec::new(),
            object_instances: Vec::new(),
            next_id: INSTANCE_BASE,
            next_depth_order: 0,
            room: -1,
            layers: Vec::new(),
            next_element_id: ELEMENT_ID_BASE + 100_000,
            target_room: -1,
            next_room: None,
            restart_requested: false,
            ended: false,
            ticks: 0,
            fps: 60.0,
            delta_time_us: None,
            input: Input::default(),
            pads: Default::default(),
            launch_args: Vec::new(),
            variables: FxHashMap::default(),
            canvas: None,
            presented: None,
            drawing_to_window: false,
            color: Color::WHITE,
            alpha: 1.0,
            circle_precision: 24,
            text_style: Default::default(),
            audio: Default::default(),
            render: RenderState::new(),
            gui_size: None,
            gui_transform: [1.0, 1.0, 0.0, 0.0],
            root: PathBuf::from("."),
            bundle_root: PathBuf::from("."),
            save_root: PathBuf::from("."),
            save_root_explicit: false,
            target_os: 0,
            score: 0.0,
            lives: -1.0,
            health: 100.0,
            async_load: -1,
            destroying: FxHashSet::default(),
            pending_destroy: FxHashSet::default(),
            destroyed_instances: FxHashSet::default(),
            deactivated: FxHashSet::default(),
            method_bound_instances: FxHashSet::default(),
            detached_instances: FxHashMap::default(),
            persistent_rooms: FxHashMap::default(),
            pending_game: None,
            runtime_sequences: std::collections::BTreeMap::new(),
            next_sequence_id: 100_000,
            layer_sequences: std::collections::BTreeMap::new(),
            next_sequence_elem: crate::room_layers::ELEMENT_ID_BASE + 500_000,
            audio_buses: {
                let mut map = std::collections::BTreeMap::new();
                map.insert(0, make_audio_bus_struct(0));
                map
            },
            next_audio_bus: 1,
            game_generation: 0,
            #[cfg(feature = "gpu")]
            gpu_shader_exec: None,
            #[cfg(feature = "gpu")]
            gpu_shader_init_attempted: false,
            #[cfg(feature = "gpu")]
            force_gpu_shaders: false,
        }
    }
}

impl World {
    #[inline]
    pub(crate) fn alloc_depth_order(&mut self) -> u64 {
        self.next_depth_order = self.next_depth_order.saturating_add(1);
        self.next_depth_order
    }

    fn ensure_count_tables(&mut self) {
        let len = self.assets.objects.len();
        if self.object_counts.len() < len {
            self.object_counts.resize(len, 0);
            self.ancestor_counts.resize(len, 0);
        }
        if self.object_instances.len() < len {
            self.object_instances.resize_with(len, Vec::new);
        }
    }

    pub(crate) fn push_object_instance(&mut self, object: i32, id: i32) {
        if let Ok(obj_usize) = usize::try_from(object) {
            if obj_usize >= self.object_instances.len() {
                self.object_instances.resize_with(obj_usize + 1, Vec::new);
            }
            self.object_instances[obj_usize].push(id);
        }
    }

    pub(crate) fn remove_object_instance(&mut self, object: i32, id: i32) {
        if let Ok(obj_usize) = usize::try_from(object) {
            if let Some(bucket) = self.object_instances.get_mut(obj_usize) {
                if let Some(pos) = bucket.iter().position(|&x| x == id) {
                    bucket.remove(pos);
                }
            }
        }
    }

    pub(crate) fn add_active_counts(&mut self, object: i32) {
        self.active_count += 1;
        if let Some(obj_usize) = usize::try_from(object).ok() {
            if obj_usize < self.object_counts.len() {
                self.object_counts[obj_usize] = self.object_counts[obj_usize].saturating_add(1);
                if let Some(obj) = self.assets.objects.get(obj_usize) {
                    for &anc in &obj.ancestors {
                        if let Some(slot) = self.ancestor_counts.get_mut(anc as usize) {
                            *slot = slot.saturating_add(1);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn sub_active_counts(&mut self, object: i32) {
        self.active_count = self.active_count.saturating_sub(1);
        if let Some(obj_usize) = usize::try_from(object).ok() {
            if obj_usize < self.object_counts.len() {
                self.object_counts[obj_usize] = self.object_counts[obj_usize].saturating_sub(1);
                if let Some(obj) = self.assets.objects.get(obj_usize) {
                    for &anc in &obj.ancestors {
                        if let Some(slot) = self.ancestor_counts.get_mut(anc as usize) {
                            *slot = slot.saturating_sub(1);
                        }
                    }
                }
            }
        }
    }

    pub fn deactivate_instance(&mut self, id: i32) {
        if self.pending_destroy.contains(&id) {
            return;
        }
        if let Some(obj) = self.instances.get(&id).map(|i| i.object) {
            if self.deactivated.insert(id) {
                self.sub_active_counts(obj);
            }
        }
    }

    pub fn activate_instance(&mut self, id: i32) {
        if self.deactivated.remove(&id) && !self.pending_destroy.contains(&id) {
            if let Some(obj) = self.instances.get(&id).map(|i| i.object) {
                self.add_active_counts(obj);
            }
        }
    }

    pub fn activate_all(&mut self) {
        let ids: Vec<i32> = self.deactivated.drain().collect();
        for id in ids {
            if !self.pending_destroy.contains(&id) {
                if let Some(obj) = self.instances.get(&id).map(|i| i.object) {
                    self.add_active_counts(obj);
                }
            }
        }
    }

    pub fn change_instance_object(&mut self, id: i32, new_obj: i32) {
        let active = !self.deactivated.contains(&id) && !self.pending_destroy.contains(&id);
        let old_obj = match self.instances.get_mut(&id) {
            Some(inst) => {
                let old = inst.object;
                inst.object = new_obj;
                old
            }
            None => return,
        };
        if old_obj != new_obj {
            self.remove_object_instance(old_obj, id);
            self.push_object_instance(new_obj, id);
            if active {
                self.sub_active_counts(old_obj);
                self.add_active_counts(new_obj);
            }
        }
    }

    #[inline]
    pub fn is_destroyed_instance(&self, id: i32) -> bool {
        self.pending_destroy.contains(&id)
            || (self.destroyed_instances.contains(&id) && !self.instances.contains_key(&id))
    }

    pub fn remove_destroyed(&mut self) {
        if self.pending_destroy.is_empty() {
            return;
        }
        for id in self.pending_destroy.drain() {
            self.deactivated.remove(&id);
            if let Some(inst) = self.instances.remove(&id) {
                self.destroyed_instances.insert(id);
                if let Ok(obj_usize) = usize::try_from(inst.object) {
                    if let Some(bucket) = self.object_instances.get_mut(obj_usize) {
                        if let Some(pos) = bucket.iter().position(|&x| x == id) {
                            bucket.remove(pos);
                        }
                    }
                }
                if self.method_bound_instances.remove(&id) {
                    let mut data = crate::value::StructData {
                        fields: inst.vars,
                        ..Default::default()
                    };
                    data.fields.entry(Arc::from("id")).or_insert(Value::Int(id));
                    data.fields
                        .entry(Arc::from("object_index"))
                        .or_insert(Value::Int(inst.object));
                    data.fields
                        .entry(Arc::from("x"))
                        .or_insert(Value::Real(inst.x));
                    data.fields
                        .entry(Arc::from("y"))
                        .or_insert(Value::Real(inst.y));
                    data.fields
                        .entry(Arc::from("depth"))
                        .or_insert(Value::Real(inst.depth));
                    data.fields
                        .entry(Arc::from("layer"))
                        .or_insert(Value::Int(inst.layer));
                    data.fields
                        .entry(Arc::from("sprite_index"))
                        .or_insert(Value::Int(inst.sprite_index));
                    data.fields
                        .entry(Arc::from("image_index"))
                        .or_insert(Value::Real(inst.image_index));
                    data.fields
                        .entry(Arc::from("image_xscale"))
                        .or_insert(Value::Real(inst.image_xscale));
                    data.fields
                        .entry(Arc::from("image_yscale"))
                        .or_insert(Value::Real(inst.image_yscale));
                    data.fields
                        .entry(Arc::from("image_angle"))
                        .or_insert(Value::Real(inst.image_angle));
                    data.fields
                        .entry(Arc::from("image_blend"))
                        .or_insert(Value::Int(inst.image_blend as i32));
                    data.fields
                        .entry(Arc::from("image_alpha"))
                        .or_insert(Value::Real(inst.image_alpha));
                    data.fields
                        .entry(Arc::from("visible"))
                        .or_insert(Value::Bool(inst.visible));
                    self.detached_instances
                        .insert(id, std::rc::Rc::new(std::cell::RefCell::new(data)));
                }
            }
        }
        self.order.retain(|id| self.instances.contains_key(id));
        for layer in &mut self.layers {
            if let LayerData::Instances(instances) = &mut layer.data {
                instances.retain(|id| self.instances.contains_key(id));
            }
        }
    }

    #[inline]
    pub fn has_any_for_selector(&self, selector: i32) -> bool {
        match selector {
            -3 => self.active_count > 0,
            id if id >= INSTANCE_BASE => {
                !self.pending_destroy.contains(&id)
                    && !self.deactivated.contains(&id)
                    && self.instances.contains_key(&id)
            }
            obj if obj >= 0 => self
                .ancestor_counts
                .get(obj as usize)
                .is_some_and(|&c| c > 0),
            _ => false,
        }
    }

    #[inline]
    pub fn count_for_selector(&self, selector: i32) -> usize {
        match selector {
            -3 => self.active_count,
            id if id >= INSTANCE_BASE => usize::from(
                !self.pending_destroy.contains(&id)
                    && !self.deactivated.contains(&id)
                    && self.instances.contains_key(&id),
            ),
            obj if obj >= 0 => self
                .ancestor_counts
                .get(obj as usize)
                .copied()
                .unwrap_or(0) as usize,
            _ => 0,
        }
    }

    pub fn first(&self, selector: i32) -> Option<i32> {
        if !self.has_any_for_selector(selector) {
            return None;
        }
        if selector >= INSTANCE_BASE {
            return Some(selector);
        }
        self.order
            .iter()
            .copied()
            .find(|id| self.matches(*id, selector))
    }

    pub fn select(&self, selector: i32) -> Vec<i32> {
        if !self.has_any_for_selector(selector) {
            return Vec::new();
        }
        if selector >= INSTANCE_BASE {
            return vec![selector];
        }
        self.order
            .iter()
            .copied()
            .filter(|id| self.matches(*id, selector))
            .collect()
    }

    #[inline]
    pub(crate) fn matches(&self, id: i32, selector: i32) -> bool {
        !self.pending_destroy.contains(&id)
            && !self.deactivated.contains(&id)
            && self.instances.get(&id).is_some_and(|instance| {
                selector == -3
                    || id == selector
                    || ((0..INSTANCE_BASE).contains(&selector)
                        && self.is_a(instance.object, selector))
            })
    }

    #[inline]
    pub fn is_a(&self, object: i32, ancestor: i32) -> bool {
        if object == ancestor {
            return true;
        }
        self.assets
            .objects
            .get(object as usize)
            .is_some_and(|obj| obj.ancestors.contains(&ancestor))
    }

    #[inline]
    pub fn room_asset(&self) -> Option<&Room> {
        self.assets.rooms.get(self.room as usize)
    }

    #[inline]
    pub(crate) fn get_instance_field(&self, id: i32, field: InstField) -> Option<Value> {
        let instance = self.instances.get(&id)?;
        use InstField::*;
        Some(match field {
            Id => Value::Int(id),
            ObjectIndex => Value::Int(instance.object),
            InstanceCount => Value::Int(self.active_count as i32),
            X => Value::Real(instance.x),
            Y => Value::Real(instance.y),
            XStart => Value::Real(instance.xstart),
            YStart => Value::Real(instance.ystart),
            XPrevious => Value::Real(instance.xprevious),
            YPrevious => Value::Real(instance.yprevious),
            HSpeed => Value::Real(instance.hspeed),
            VSpeed => Value::Real(instance.vspeed),
            Speed => Value::Real(instance.speed),
            Direction => Value::Real(instance.direction),
            Friction => Value::Real(instance.friction),
            Gravity => Value::Real(instance.gravity),
            GravityDirection => Value::Real(instance.gravity_direction),
            SpriteIndex => Value::Int(instance.sprite_index),
            MaskIndex => Value::Int(instance.mask_index),
            ImageIndex => Value::Real(instance.image_index),
            ImageSpeed => Value::Real(instance.image_speed),
            ImageXScale => Value::Real(instance.image_xscale),
            ImageYScale => Value::Real(instance.image_yscale),
            ImageAngle => Value::Real(instance.image_angle),
            ImageAlpha => Value::Real(instance.image_alpha),
            ImageBlend => Value::Int(instance.image_blend as i32),
            Depth => Value::Real(instance.depth),
            Layer => Value::Int(instance.layer),
            Visible => Value::Bool(instance.visible),
            Solid => Value::Bool(instance.solid),
            Persistent => Value::Bool(instance.persistent),
            PathIndex => Value::Int(instance.path_index),
            PathPosition => Value::Real(instance.path_position),
            PathPositionPrevious => Value::Real(instance.path_positionprevious),
            PathSpeed => Value::Real(instance.path_speed),
            PathScale => Value::Real(instance.path_scale),
            PathOrientation => Value::Real(instance.path_orientation),
            PathEndAction => Value::Int(instance.path_endaction),
            TimelineIndex => Value::Int(instance.timeline_index),
            TimelinePosition => Value::Real(instance.timeline_position),
            TimelineSpeed => Value::Real(instance.timeline_speed),
            TimelineRunning => Value::Bool(instance.timeline_running),
            TimelineLoop => Value::Bool(instance.timeline_loop),
            InSequence | DrawnBySequence => Value::Bool(false),
            SequenceInstance => Value::Int(-1),
            Alarm => {
                if let Some(arr) = &instance.alarm_array {
                    Value::Array(arr.clone())
                } else {
                    Value::array(instance.alarm.iter().map(|&v| Value::Int(v)).collect())
                }
            }
            SpriteWidth | SpriteHeight | SpriteXOffset | SpriteYOffset | ImageNumber => {
                let sprite = self.assets.graphics.sprite(instance.sprite_index);
                let value = sprite
                    .map(|sprite| match field {
                        SpriteWidth => f64::from(sprite.size[0]) * instance.image_xscale,
                        SpriteHeight => f64::from(sprite.size[1]) * instance.image_yscale,
                        SpriteXOffset => sprite.origin[0] * instance.image_xscale,
                        SpriteYOffset => sprite.origin[1] * instance.image_yscale,
                        _ => sprite.frames.len() as f64,
                    })
                    .unwrap_or_default();
                Value::Real(value)
            }
            BBoxLeft | BBoxTop | BBoxRight | BBoxBottom => {
                Value::Real(
                    self.bounds(id, [instance.x, instance.y])
                        .map(|rect| match field {
                            BBoxLeft => rect[0],
                            BBoxTop => rect[1],
                            BBoxRight => {
                                if rect[2] > rect[0] {
                                    rect[2] - 1.0
                                } else {
                                    rect[0]
                                }
                            }
                            _ => {
                                if rect[3] > rect[1] {
                                    rect[3] - 1.0
                                } else {
                                    rect[1]
                                }
                            }
                        })
                        .unwrap_or_default(),
                )
            }
        })
    }

    pub fn get_instance_var(&self, id: i32, name: &str) -> Option<Value> {
        if let Some(field) = InstField::from_name(name) {
            return self.get_instance_field(id, field);
        }
        self.instances.get(&id)?.vars.get(name).cloned()
    }

    pub fn alloc_element_id(&mut self) -> i32 {
        let id = self.next_element_id;
        self.next_element_id = self.next_element_id.saturating_add(1);
        id
    }

    #[inline]
    pub(crate) fn set_instance_field(
        &mut self,
        id: i32,
        field: InstField,
        value: Value,
    ) -> Result<()> {
        let layer_depth = if field == InstField::Layer {
            let target_layer = value.id();
            self.layers
                .iter()
                .find(|layer| layer.id == target_layer)
                .map(|layer| f64::from(layer.depth))
        } else {
            None
        };
        let depth_order_changed = match field {
            InstField::Depth => {
                let new_depth = value.real();
                self.instances
                    .get(&id)
                    .is_some_and(|inst| inst.depth != new_depth || inst.layer != -1)
            }
            InstField::Layer => {
                let target_layer = value.id();
                self.instances
                    .get(&id)
                    .is_some_and(|inst| inst.layer != target_layer)
            }
            _ => false,
        };
        let new_depth_order = depth_order_changed.then(|| self.alloc_depth_order());
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or_else(|| Error::new(format!("unknown instance {id}")))?;
        use InstField::*;
        match field {
            X => instance.x = value.real(),
            Y => instance.y = value.real(),
            XStart => instance.xstart = value.real(),
            YStart => instance.ystart = value.real(),
            XPrevious => instance.xprevious = value.real(),
            YPrevious => instance.yprevious = value.real(),
            Depth => {
                instance.depth = value.real();
                instance.layer = -1;
                if let Some(order) = new_depth_order {
                    instance.depth_order = order;
                }
            }
            Layer => {
                instance.layer = value.id();
                if let Some(depth) = layer_depth {
                    instance.depth = depth;
                }
                if let Some(order) = new_depth_order {
                    instance.depth_order = order;
                }
            }
            Direction => {
                instance.direction = value.real();
                let (sin, cos) = instance.direction.to_radians().sin_cos();
                instance.hspeed = cos * instance.speed;
                instance.vspeed = -sin * instance.speed;
            }
            Speed => {
                instance.speed = value.real();
                let (sin, cos) = instance.direction.to_radians().sin_cos();
                instance.hspeed = cos * instance.speed;
                instance.vspeed = -sin * instance.speed;
            }
            HSpeed => {
                instance.hspeed = value.real();
                let (h, v) = (instance.hspeed, instance.vspeed);
                if h != 0.0 || v != 0.0 {
                    instance.direction = (-v).atan2(h).to_degrees().rem_euclid(360.0);
                }
                instance.speed = h.hypot(v);
            }
            VSpeed => {
                instance.vspeed = value.real();
                let (h, v) = (instance.hspeed, instance.vspeed);
                if h != 0.0 || v != 0.0 {
                    instance.direction = (-v).atan2(h).to_degrees().rem_euclid(360.0);
                }
                instance.speed = h.hypot(v);
            }
            Friction => instance.friction = value.real(),
            Gravity => instance.gravity = value.real(),
            GravityDirection => instance.gravity_direction = value.real(),
            SpriteIndex => instance.sprite_index = value.id(),
            MaskIndex => instance.mask_index = value.id(),
            ImageIndex => instance.image_index = value.real(),
            ImageSpeed => instance.image_speed = value.real(),
            ImageXScale => instance.image_xscale = value.real(),
            ImageYScale => instance.image_yscale = value.real(),
            ImageAngle => instance.image_angle = value.real(),
            ImageAlpha => instance.image_alpha = value.real(),
            ImageBlend => instance.image_blend = value.id() as u32 & 0x00ff_ffff,
            Visible => instance.visible = value.truth(),
            Solid => instance.solid = value.truth(),
            Persistent => instance.persistent = value.truth(),
            PathIndex => instance.path_index = value.id(),
            PathPosition => instance.path_position = value.real(),
            PathPositionPrevious => instance.path_positionprevious = value.real(),
            PathSpeed => instance.path_speed = value.real(),
            PathScale => instance.path_scale = value.real(),
            PathOrientation => instance.path_orientation = value.real(),
            PathEndAction => instance.path_endaction = value.id(),
            TimelineIndex => instance.timeline_index = value.id(),
            TimelinePosition => instance.timeline_position = value.real(),
            TimelineSpeed => instance.timeline_speed = value.real(),
            TimelineRunning => instance.timeline_running = value.truth(),
            TimelineLoop => instance.timeline_loop = value.truth(),
            Alarm => {
                if let Value::Array(arr) = value {
                    instance.alarm_array = Some(arr);
                } else {
                    instance.set_alarm(0, value.id());
                }
            }
            Id | ObjectIndex => {
                return Err(Error::new(format!("read-only instance property {field:?}")));
            }
            SpriteWidth | SpriteHeight | SpriteXOffset | SpriteYOffset | ImageNumber
            | BBoxLeft | BBoxTop | BBoxRight | BBoxBottom | InstanceCount | InSequence
            | SequenceInstance | DrawnBySequence => {}
        }
        Ok(())
    }

    pub fn set_instance_var(&mut self, id: i32, name: Arc<str>, value: Value) -> Result<()> {
        if let Some(field) = InstField::from_name(&name) {
            return self.set_instance_field(id, field, value);
        }
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or_else(|| Error::new(format!("unknown instance {id}")))?;
        instance.vars.insert(name, value);
        Ok(())
    }

    pub(crate) fn get_builtin_field(
        &self,
        var: BuiltinVar,
        context: &Context,
        info: &GameInfo,
    ) -> Option<Value> {
        use BuiltinVar::*;
        Some(match var {
            Room => Value::Int(self.room),
            RoomFirst => self
                .variables
                .get("room_first")
                .cloned()
                .unwrap_or(Value::Int(0)),
            RoomLast => self
                .variables
                .get("room_last")
                .cloned()
                .unwrap_or(Value::Int(self.assets.rooms.len() as i32 - 1)),
            RoomWidth => {
                Value::Int(self.room_asset().map(|room| room.width).unwrap_or(0) as i32)
            }
            RoomHeight => {
                Value::Int(self.room_asset().map(|room| room.height).unwrap_or(0) as i32)
            }
            RoomCaption => Value::Text(Arc::from(
                self.render
                    .window_caption
                    .as_deref()
                    .unwrap_or(&info.display_name),
            )),
            RoomPersistent => Value::Bool(self.room_asset().is_some_and(|r| r.persistent)),
            RoomSpeed | Fps | FpsReal => Value::Real(self.fps),
            DeltaTime => Value::Real(
                self.delta_time_us
                    .unwrap_or_else(|| 1_000_000.0 / self.fps.max(1.0)),
            ),
            CurrentTime => Value::Real(self.ticks as f64 * (1000.0 / self.fps)),
            CurrentYear | CurrentMonth | CurrentDay | CurrentWeekday | CurrentHour
            | CurrentMinute | CurrentSecond => {
                let (y, m, d, hh, mm, ss, wday, _) = crate::builtins::now_datetime_parts();
                Value::Int(match var {
                    CurrentYear => y,
                    CurrentMonth => m,
                    CurrentDay => d,
                    CurrentWeekday => wday,
                    CurrentHour => hh,
                    CurrentMinute => mm,
                    _ => ss,
                })
            }
            InstanceCount => Value::Int(self.active_count as i32),
            InstanceId => Value::array(
                self.order
                    .iter()
                    .copied()
                    .filter(|id| {
                        !self.deactivated.contains(id) && !self.pending_destroy.contains(id)
                    })
                    .map(Value::Int)
                    .collect(),
            ),
            KeyboardLastKey => Value::Int(self.input.last),
            KeyboardKey => Value::Int(self.input.down.iter().next_back().copied().unwrap_or(0)),
            KeyboardLastChar => Value::Text(Arc::from(self.input.last_char.as_str())),
            KeyboardString => Value::Text(Arc::from(self.input.keyboard_string.as_str())),
            MouseX => Value::Real(self.mouse_world_pos()[0]),
            MouseY => Value::Real(self.mouse_world_pos()[1]),
            MouseButton => Value::Int(
                self.input
                    .mouse_down
                    .iter()
                    .next_back()
                    .copied()
                    .unwrap_or(0),
            ),
            MouseLastButton => Value::Int(self.input.mouse_last_button),
            OsType => Value::Int(self.target_os),
            OsBrowser | BrowserNotABrowser => Value::Int(-1),
            OsDevice => Value::Int(-1),
            OsVersion => Value::Int(0),
            PointerNull | PointerInvalid | Undefined => Value::Undefined,
            ApplicationSurface => Value::Int(if self.render.application_surface_enabled {
                0
            } else {
                -1
            }),
            AudioBusMain => self
                .audio_buses
                .get(&0)
                .cloned()
                .unwrap_or_else(|| make_audio_bus_struct(0)),
            WorkingDirectory | ProgramDirectory | TempDirectory | GameSaveId => {
                let directory = match var {
                    ProgramDirectory => &self.bundle_root,
                    GameSaveId => &self.save_root,
                    _ => &self.root,
                };
                Value::Text(Arc::from(format!(
                    "{}{sep}",
                    directory.display(),
                    sep = std::path::MAIN_SEPARATOR
                )))
            }
            GameDisplayName => Value::Text(info.display_name.clone()),
            GameProjectName => Value::Text(info.name.clone()),
            GameId => Value::Int(info.game_id as i32),
            EventType => Value::Int(context.event.map(|(_, k, _)| k as i32).unwrap_or(0)),
            EventNumber => Value::Int(context.event.map(|(_, _, s)| s as i32).unwrap_or(0)),
            EventObject => Value::Int(context.event.map(|(o, _, _)| o as i32).unwrap_or(-1)),
            EventAction => Value::Int(0),
            Score => Value::Real(self.score),
            Lives => Value::Real(self.lives),
            Health => Value::Real(self.health),
            DebugMode => Value::Bool(false),
            DisplayAA => Value::Int(0),
            AsyncLoad => Value::Int(self.async_load),
            ViewEnabled => return self.variables.get("view_enabled").cloned(),
            ViewVisible => return self.variables.get("view_visible").cloned(),
            ViewXView => return self.variables.get("view_xview").cloned(),
            ViewYView => return self.variables.get("view_yview").cloned(),
            ViewWView => return self.variables.get("view_wview").cloned(),
            ViewHView => return self.variables.get("view_hview").cloned(),
            ViewXPort => return self.variables.get("view_xport").cloned(),
            ViewYPort => return self.variables.get("view_yport").cloned(),
            ViewWPort => return self.variables.get("view_wport").cloned(),
            ViewHPort => return self.variables.get("view_hport").cloned(),
            ViewCamera => return self.variables.get("view_camera").cloned(),
            ViewCurrent => return self.variables.get("view_current").cloned(),
            ViewSurfaceId => return self.variables.get("view_surface_id").cloned(),
            BackgroundColor => return self.variables.get("background_color").cloned(),
            BackgroundShowColor => return self.variables.get("background_showcolor").cloned(),
        })
    }

    pub fn get_builtin_var(&self, name: &str) -> Option<Value> {
        if name == "audio_bus_main" {
            return self.audio_buses.get(&0).cloned();
        }
        self.variables.get(name).cloned()
    }

    pub(crate) fn set_builtin_field(&mut self, var: BuiltinVar, value: &Value) -> Result<bool> {
        use BuiltinVar::*;
        match var {
            Room => self.next_room = Some(value.id()),
            RoomSpeed => {
                if !value.real().is_finite() || !(1.0..=1000.0).contains(&value.real()) {
                    return Err(Error::new("room_speed must be between 1 and 1000"));
                }
                self.fps = value.real();
            }
            RoomCaption => self.render.window_caption = Some(value.to_string()),
            RoomPersistent => {
                if let Some(room) = self.assets.rooms.get_mut(self.room as usize) {
                    room.persistent = value.truth();
                }
            }
            KeyboardLastKey => self.input.last = value.id(),
            KeyboardLastChar => self.input.last_char = value.to_string(),
            KeyboardString => self.input.keyboard_string = value.to_string(),
            MouseButton => {
                self.input.mouse_down.clear();
                let b = value.id();
                if b > 0 {
                    self.input.mouse_down.insert(b);
                }
            }
            MouseLastButton => self.input.mouse_last_button = value.id(),
            Score => self.score = value.real(),
            Lives => self.lives = value.real(),
            Health => self.health = value.real(),
            ViewEnabled => {
                self.variables
                    .insert(Arc::from("view_enabled"), value.clone());
            }
            ViewVisible => {
                self.variables
                    .insert(Arc::from("view_visible"), value.clone());
            }
            ViewXView => {
                self.variables
                    .insert(Arc::from("view_xview"), value.clone());
            }
            ViewYView => {
                self.variables
                    .insert(Arc::from("view_yview"), value.clone());
            }
            ViewWView => {
                self.variables
                    .insert(Arc::from("view_wview"), value.clone());
            }
            ViewHView => {
                self.variables
                    .insert(Arc::from("view_hview"), value.clone());
            }
            ViewXPort => {
                self.variables
                    .insert(Arc::from("view_xport"), value.clone());
            }
            ViewYPort => {
                self.variables
                    .insert(Arc::from("view_yport"), value.clone());
            }
            ViewWPort => {
                self.variables
                    .insert(Arc::from("view_wport"), value.clone());
            }
            ViewHPort => {
                self.variables
                    .insert(Arc::from("view_hport"), value.clone());
            }
            ViewCamera => {
                self.variables
                    .insert(Arc::from("view_camera"), value.clone());
            }
            ViewCurrent => {
                self.variables
                    .insert(Arc::from("view_current"), value.clone());
            }
            ViewSurfaceId => {
                self.variables
                    .insert(Arc::from("view_surface_id"), value.clone());
            }
            BackgroundColor => {
                self.variables
                    .insert(Arc::from("background_color"), value.clone());
            }
            BackgroundShowColor => {
                self.variables
                    .insert(Arc::from("background_showcolor"), value.clone());
            }
            ApplicationSurface => {
                self.variables
                    .insert(Arc::from("application_surface"), value.clone());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn set_builtin_var(&mut self, name: &str, value: &Value) -> Result<bool> {
        match BuiltinVar::from_name(name) {
            Some(var) => self.set_builtin_field(var, value),
            None => Ok(false),
        }
    }

    pub fn mouse_world_pos(&self) -> [f64; 2] {
        let [mx, my] = self.input.mouse_pos;
        let views = self.visible_viewports();
        if let Some(view) = views.first() {
            let [vx, vy, vw, vh] = view.rect;
            let [px, py, pw, ph] = view.port;
            if pw > 0.0 && ph > 0.0 {
                return [
                    vx + (mx - px) * (vw / pw),
                    vy + (my - py) * (vh / ph),
                ];
            }
        }
        [mx, my]
    }

    pub fn sync_camera_to_views(&mut self, camera_id: i32) {
        let Some(cam) = self.render.cameras.get(&camera_id) else {
            return;
        };
        let (cx, cy, cw, ch) = (cam.x, cam.y, cam.width, cam.height);
        for index in 0..8 {
            if self.view_camera(index) == camera_id {
                for (name, val) in [
                    ("view_xview", cx),
                    ("view_yview", cy),
                    ("view_wview", cw),
                    ("view_hview", ch),
                ] {
                    if let Some(Value::Array(arr)) = self.variables.get(name) {
                        let mut arr = arr.borrow_mut();
                        if index < arr.len() {
                            arr[index] = Value::Real(val);
                        }
                    }
                }
            }
        }
    }

    #[inline]
    fn instance_sprite(&self, instance: &Instance) -> Option<&crate::graphics::Sprite> {
        let mask = instance.mask_index;
        self.assets.graphics.sprite(if mask < 0 {
            instance.sprite_index
        } else {
            mask
        })
    }

    #[inline]
    fn sprite_collision_bounds(sprite: &crate::graphics::Sprite) -> [f64; 4] {
        // Legacy GMS1/2 sprites sometimes store exclusive right == width or
        // bottom == height (e.g. Kris's 19x38 sprites have bbox_bottom = 38),
        // which adds an extra scaled row and softlocks tight diagonal stairs.
        // Intentionally extended manual hitboxes (right > width or
        // bottom > height, e.g. spr_queenart_red_middlepoint 40x60 with
        // bbox_bottom = 69) must NOT be clamped.
        let w = sprite.size[0] as i32;
        let h = sprite.size[1] as i32;
        let right = if w > 0 && sprite.bounds[2] == w && sprite.bounds[0] < w {
            w - 1
        } else {
            sprite.bounds[2]
        };
        let bottom = if h > 0 && sprite.bounds[3] == h && sprite.bounds[1] < h {
            h - 1
        } else {
            sprite.bounds[3]
        };
        [
            f64::from(sprite.bounds[0]),
            f64::from(sprite.bounds[1]),
            f64::from(right) + 1.0,
            f64::from(bottom) + 1.0,
        ]
    }

    #[inline]
    pub fn instance_bounds(&self, instance: &Instance, position: [f64; 2]) -> Option<[f64; 4]> {
        let sprite = self.instance_sprite(instance)?;
        let xscale = instance.image_xscale;
        let yscale = instance.image_yscale;
        let [bl, bt, br, bb] = Self::sprite_collision_bounds(sprite);
        let lx0 = (bl - sprite.origin[0]) * xscale;
        let lx1 = (br - sprite.origin[0]) * xscale;
        let ly0 = (bt - sprite.origin[1]) * yscale;
        let ly1 = (bb - sprite.origin[1]) * yscale;
        if instance.image_angle == 0.0 {
            return Some([
                position[0] + lx0.min(lx1),
                position[1] + ly0.min(ly1),
                position[0] + lx0.max(lx1),
                position[1] + ly0.max(ly1),
            ]);
        }
        let (sin, cos) = instance.image_angle.to_radians().sin_cos();
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for lx in [lx0, lx1] {
            for ly in [ly0, ly1] {
                let wx = position[0] + lx * cos + ly * sin;
                let wy = position[1] - lx * sin + ly * cos;
                min_x = min_x.min(wx);
                max_x = max_x.max(wx);
                min_y = min_y.min(wy);
                max_y = max_y.max(wy);
            }
        }
        Some([min_x, min_y, max_x, max_y])
    }

    #[inline]
    pub fn bounds(&self, id: i32, position: [f64; 2]) -> Option<[f64; 4]> {
        let instance = self.instances.get(&id)?;
        self.instance_bounds(instance, position)
    }

    #[inline]
    fn instance_collider(&self, instance: &Instance, position: [f64; 2]) -> Option<Collider<'_>> {
        let sprite = self.instance_sprite(instance)?;
        let xscale = instance.image_xscale;
        let yscale = instance.image_yscale;
        if xscale == 0.0 || yscale == 0.0 {
            return None;
        }
        let local_bounds = Self::sprite_collision_bounds(sprite);
        let lx0 = (local_bounds[0] - sprite.origin[0]) * xscale;
        let lx1 = (local_bounds[2] - sprite.origin[0]) * xscale;
        let ly0 = (local_bounds[1] - sprite.origin[1]) * yscale;
        let ly1 = (local_bounds[3] - sprite.origin[1]) * yscale;
        let (sin, cos, aabb, corners) = if instance.image_angle == 0.0 {
            let min_x = position[0] + lx0.min(lx1);
            let max_x = position[0] + lx0.max(lx1);
            let min_y = position[1] + ly0.min(ly1);
            let max_y = position[1] + ly0.max(ly1);
            (
                0.0,
                1.0,
                [min_x, min_y, max_x, max_y],
                [[min_x, min_y], [max_x, min_y], [max_x, max_y], [min_x, max_y]],
            )
        } else {
            let (sin, cos) = instance.image_angle.to_radians().sin_cos();
            let p0 = [
                position[0] + lx0 * cos + ly0 * sin,
                position[1] - lx0 * sin + ly0 * cos,
            ];
            let p1 = [
                position[0] + lx1 * cos + ly0 * sin,
                position[1] - lx1 * sin + ly0 * cos,
            ];
            let p2 = [
                position[0] + lx1 * cos + ly1 * sin,
                position[1] - lx1 * sin + ly1 * cos,
            ];
            let p3 = [
                position[0] + lx0 * cos + ly1 * sin,
                position[1] - lx0 * sin + ly1 * cos,
            ];
            let min_x = p0[0].min(p1[0]).min(p2[0]).min(p3[0]);
            let max_x = p0[0].max(p1[0]).max(p2[0]).max(p3[0]);
            let min_y = p0[1].min(p1[1]).min(p2[1]).min(p3[1]);
            let max_y = p0[1].max(p1[1]).max(p2[1]).max(p3[1]);
            (sin, cos, [min_x, min_y, max_x, max_y], [p0, p1, p2, p3])
        };
        let kind = if sprite.sep_masks == 1 && !sprite.masks.is_empty() {
            let mask_idx = if sprite.masks.len() == 1 {
                0
            } else {
                ((instance.image_index + 1e-9).floor() as i64).rem_euclid(sprite.masks.len() as i64) as usize
            };
            let stride = (sprite.size[0] as usize).div_ceil(8);
            ColliderKind::Precise {
                mask: &sprite.masks[mask_idx],
                stride,
                width: sprite.size[0] as i32,
                height: sprite.size[1] as i32,
                pos: position,
                origin: sprite.origin,
                inv_xscale: 1.0 / xscale,
                inv_yscale: 1.0 / yscale,
                min_abs_scale: xscale.abs().min(yscale.abs()),
                sin,
                cos,
            }
        } else if (sprite.sep_masks == 2 || sprite.sep_masks == 0) && instance.image_angle != 0.0 {
            ColliderKind::Obb {
                corners,
                pos: position,
                origin: sprite.origin,
                inv_xscale: 1.0 / xscale,
                inv_yscale: 1.0 / yscale,
                sin,
                cos,
                local_bounds,
                rect_mask: sprite.sep_masks == 0,
            }
        } else {
            ColliderKind::Aabb
        };
        Some(Collider { aabb, kind })
    }

    #[inline]
    pub fn instances_collide(
        &self,
        a: &Instance,
        pos_a: [f64; 2],
        b: &Instance,
        pos_b: [f64; 2],
    ) -> bool {
        let Some(ca) = self.instance_collider(a, pos_a) else {
            return false;
        };
        let Some(cb) = self.instance_collider(b, pos_b) else {
            return false;
        };
        ca.intersects(&cb)
    }

    pub fn instance_collision(
        &self,
        id: i32,
        position: [f64; 2],
        selector: i32,
        solid: bool,
    ) -> Option<i32> {
        if !self.has_any_for_selector(selector) {
            return None;
        }
        let source = self.instances.get(&id)?;
        let src_collider = self.instance_collider(source, position)?;
        if selector >= INSTANCE_BASE {
            if selector == id {
                return None;
            }
            let target = self.instances.get(&selector)?;
            if solid && !target.solid {
                return None;
            }
            return self
                .instance_collider(target, [target.x, target.y])
                .filter(|c| src_collider.intersects(c))
                .map(|_| selector);
        }
        self.order.iter().copied().find(|&other_id| {
            other_id != id
                && self.matches(other_id, selector)
                && self.instances.get(&other_id).is_some_and(|target| {
                    if solid && !target.solid {
                        return false;
                    }
                    self.instance_collider(target, [target.x, target.y])
                        .is_some_and(|c| src_collider.intersects(&c))
                })
        })
    }

    pub fn instance_collision_list(
        &self,
        id: i32,
        position: [f64; 2],
        selector: i32,
        solid: bool,
    ) -> Vec<i32> {
        if !self.has_any_for_selector(selector) {
            return Vec::new();
        }
        let Some(source) = self.instances.get(&id) else {
            return Vec::new();
        };
        let Some(src_collider) = self.instance_collider(source, position) else {
            return Vec::new();
        };
        if selector >= INSTANCE_BASE {
            if selector == id {
                return Vec::new();
            }
            let Some(target) = self.instances.get(&selector) else {
                return Vec::new();
            };
            if solid && !target.solid {
                return Vec::new();
            }
            return if self
                .instance_collider(target, [target.x, target.y])
                .is_some_and(|c| src_collider.intersects(&c))
            {
                vec![selector]
            } else {
                Vec::new()
            };
        }
        self.order
            .iter()
            .copied()
            .filter(|&other_id| {
                other_id != id
                    && self.matches(other_id, selector)
                    && self.instances.get(&other_id).is_some_and(|target| {
                        if solid && !target.solid {
                            return false;
                        }
                        self.instance_collider(target, [target.x, target.y])
                            .is_some_and(|c| src_collider.intersects(&c))
                    })
            })
            .collect()
    }

    pub fn collision_shape(
        &self,
        shape: CollisionShape,
        selector: i32,
        exclude: Option<i32>,
        precise: bool,
    ) -> Option<i32> {
        if !self.has_any_for_selector(selector) {
            return None;
        }
        if selector >= INSTANCE_BASE {
            if Some(selector) == exclude {
                return None;
            }
            let instance = self.instances.get(&selector)?;
            return self
                .instance_collider(instance, [instance.x, instance.y])
                .filter(|c| shape.intersects_collider(c, precise))
                .map(|_| selector);
        }
        self.order.iter().copied().find(|&id| {
            Some(id) != exclude
                && self.matches(id, selector)
                && self.instances.get(&id).is_some_and(|instance| {
                    self.instance_collider(instance, [instance.x, instance.y])
                        .is_some_and(|c| shape.intersects_collider(&c, precise))
                })
        })
    }

    pub fn collision_shape_list(
        &self,
        shape: CollisionShape,
        selector: i32,
        exclude: Option<i32>,
        precise: bool,
    ) -> Vec<i32> {
        if !self.has_any_for_selector(selector) {
            return Vec::new();
        }
        if selector >= INSTANCE_BASE {
            if Some(selector) == exclude {
                return Vec::new();
            }
            let Some(instance) = self.instances.get(&selector) else {
                return Vec::new();
            };
            return if self
                .instance_collider(instance, [instance.x, instance.y])
                .is_some_and(|c| shape.intersects_collider(&c, precise))
            {
                vec![selector]
            } else {
                Vec::new()
            };
        }
        self.order
            .iter()
            .copied()
            .filter(|&id| {
                Some(id) != exclude
                    && self.matches(id, selector)
                    && self.instances.get(&id).is_some_and(|instance| {
                        self.instance_collider(instance, [instance.x, instance.y])
                            .is_some_and(|c| shape.intersects_collider(&c, precise))
                    })
            })
            .collect()
    }

    fn resolve_under_base(base: &Path, path: &Path) -> Option<PathBuf> {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else if path.components().all(|component| {
            matches!(
                component,
                Component::Normal(_) | Component::ParentDir | Component::CurDir
            )
        }) {
            base.join(path)
        } else {
            return None;
        };
        match crate::vfs::canonicalize(&candidate) {
            Ok(path) => Some(path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !candidate.is_symlink() => {
                let mut tail = Vec::new();
                let mut cur = candidate.as_path();
                loop {
                    if let Ok(canon) = crate::vfs::canonicalize(cur) {
                        let mut full = canon;
                        for part in tail.into_iter().rev() {
                            full.push(part);
                        }
                        break Some(full);
                    }
                    tail.push(cur.file_name()?.to_os_string());
                    cur = cur.parent()?;
                }
            }
            Err(_) => None,
        }
    }

    fn is_allowed_path(&self, resolved: &Path) -> bool {
        resolved.starts_with(&self.save_root)
            || resolved.starts_with(&self.bundle_root)
            || resolved.starts_with(&self.root)
    }

    pub fn file_path(&self, name: &str) -> Option<PathBuf> {
        let name = name.replace('\\', "/");
        let path = Path::new(&name);
        let resolved = Self::resolve_under_base(&self.save_root, path)?;
        self.is_allowed_path(&resolved).then_some(resolved)
    }

    pub fn read_path(&self, name: &str) -> Option<PathBuf> {
        let normalized = name.replace('\\', "/");
        let path = Path::new(&normalized);
        // 1. Check shared save directory first (shadows bundled or legacy chapter-local saves).
        if let Some(save_candidate) = Self::resolve_under_base(&self.save_root, path) {
            if self.is_allowed_path(&save_candidate) && crate::vfs::is_file(&save_candidate) {
                return Some(save_candidate);
            }
        }
        // 2. Check chapter game directory directly.
        if !path.is_absolute() {
            if let Some(root_candidate) = Self::resolve_under_base(&self.root, path) {
                if self.is_allowed_path(&root_candidate) && crate::vfs::is_file(&root_candidate) {
                    return Some(root_candidate);
                }
            }
        }
        // 3. Case-insensitive search across save_root, root, and bundle_root.
        let trimmed = normalized.trim_start_matches('/');
        for base in [&self.save_root, &self.root, &self.bundle_root] {
            if let Some(found) = resolve_path_ci(base, trimmed) {
                if let Ok(canon) = crate::vfs::canonicalize(&found) {
                    if self.is_allowed_path(&canon) && crate::vfs::is_file(&canon) {
                        return Some(canon);
                    }
                }
            }
        }
        None
    }

    pub fn dir_exists(&self, name: &str) -> bool {
        let normalized = name.replace('\\', "/");
        let path = Path::new(&normalized);
        for base in [&self.save_root, &self.root, &self.bundle_root] {
            if let Some(resolved) = Self::resolve_under_base(base, path) {
                if self.is_allowed_path(&resolved) && crate::vfs::is_dir(&resolved) {
                    return true;
                }
            }
        }
        false
    }

    pub fn list_dir_merged(&self, dir: &str) -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        let bases: [&Path; 2] = [&self.save_root, &self.root];
        for base in bases {
            let target = if dir.is_empty() {
                Some(base.to_path_buf())
            } else {
                let normalized = dir.replace('\\', "/");
                Self::resolve_under_base(base, Path::new(&normalized))
                    .filter(|p| self.is_allowed_path(p))
            };
            if let Some(target) = target {
                if let Ok(names) = crate::vfs::read_dir_names(&target) {
                    for name in names {
                        if seen.insert(name.to_ascii_lowercase()) {
                            out.push(name);
                        }
                    }
                }
            }
        }
        out
    }

    pub(crate) fn draw_with(
        &mut self,
        draw: impl FnOnce(
            &Graphics,
            &mut Canvas,
            Option<&crate::shaders::PreparedShader<'_>>,
        ) -> Result<()>,
    ) -> Result<()> {
        let shader = crate::shaders::prepare_shader(
            &self.assets.graphics,
            &self.assets.shader_names,
            &self.render,
            self.canvas.as_ref(),
        );
        let screen = if self.drawing_to_window {
            &mut self.presented
        } else {
            &mut self.canvas
        };
        if let Some(target) = self.render.draw_target(screen.as_mut()) {
            draw(&self.assets.graphics, target, shader.as_ref())?;
        }
        Ok(())
    }

    pub fn paint_sprite(&mut self, style: SpriteDraw) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, None, None, false) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| graphics.draw_shaded(target, &style, shader))
    }

    pub fn paint_stretched(&mut self, style: SpriteDraw, dest_size: [f64; 2]) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, Some(dest_size), None, false) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_stretched_shaded(target, &style, dest_size, shader)
        })
    }

    pub fn paint_part(&mut self, rect: [f64; 4], style: SpriteDraw) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, None, Some(rect), false) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_part_shaded(target, rect, &style, shader)
        })
    }

    pub fn paint_background(&mut self, rect: [f64; 4], style: SpriteDraw) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, None, Some(rect), true) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_background_shaded(target, rect, &style, shader)
        })
    }

    pub fn paint_tiled(&mut self, style: SpriteDraw, background: bool) -> Result<()> {
        if self.needs_gpu_batch() {
            let (size, origin) = if background {
                match self.assets.graphics.background_size(style.id) {
                    Some(sz) => (sz.map(f64::from), [0.0; 2]),
                    None => return Ok(()),
                }
            } else {
                match self.assets.graphics.sprite(style.id) {
                    Some(sp) => (sp.size.map(f64::from), sp.origin),
                    None => return Ok(()),
                }
            };
            let step = [
                (size[0] * style.scale[0]).abs(),
                (size[1] * style.scale[1]).abs(),
            ];
            if step[0] > 0.0 && step[1] > 0.0 && step[0].is_finite() && step[1].is_finite() {
                let visible = self
                    .canvas_target()
                    .map(|c| c.visible_rect())
                    .unwrap_or([0.0, 0.0, size[0], size[1]]);
                let shift = [
                    origin[0] * style.scale[0] - (size[0] * style.scale[0]).min(0.0),
                    origin[1] * style.scale[1] - (size[1] * style.scale[1]).min(0.0),
                ];
                let start = [
                    visible[0] + (style.position[0] - shift[0] - visible[0]).rem_euclid(step[0])
                        - step[0],
                    visible[1] + (style.position[1] - shift[1] - visible[1]).rem_euclid(step[1])
                        - step[1],
                ];
                let nx = ((visible[2] / step[0]).ceil() as usize).min(256);
                let ny = ((visible[3] / step[1]).ceil() as usize).min(256);
                if self.uses_gpu_custom_shader() {
                    let mut all_ok = true;
                    for y in 0..ny + 2 {
                        for x in 0..nx + 2 {
                            let mut tile_style = style.clone();
                            tile_style.position = [
                                start[0] + x as f64 * step[0] + shift[0],
                                start[1] + y as f64 * step[1] + shift[1],
                            ];
                            let batch = if background {
                                self.build_sprite_gpu_batch(
                                    &tile_style,
                                    None,
                                    Some([0.0, 0.0, size[0], size[1]]),
                                    true,
                                )
                            } else {
                                self.build_sprite_gpu_batch(&tile_style, None, None, false)
                            };
                            if let Some(b) = batch {
                                if !self.dispatch_gpu_batch(b) {
                                    all_ok = false;
                                    break;
                                }
                            }
                        }
                        if !all_ok {
                            break;
                        }
                    }
                    if all_ok {
                        return Ok(());
                    }
                } else if self.render.gpu_recording {
                    for y in 0..ny + 2 {
                        for x in 0..nx + 2 {
                            let mut tile_style = style.clone();
                            tile_style.position = [
                                start[0] + x as f64 * step[0] + shift[0],
                                start[1] + y as f64 * step[1] + shift[1],
                            ];
                            let batch = if background {
                                self.build_sprite_gpu_batch(
                                    &tile_style,
                                    None,
                                    Some([0.0, 0.0, size[0], size[1]]),
                                    true,
                                )
                            } else {
                                self.build_sprite_gpu_batch(&tile_style, None, None, false)
                            };
                            if let Some(b) = batch {
                                self.render.gpu_frame.push_draw(b);
                            }
                        }
                    }
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_tiled_shaded(target, style, background, shader)
        })
    }

    pub fn paint_sprite_pos(
        &mut self,
        id: i32,
        frame: f64,
        corners: [[f64; 2]; 4],
        alpha: f64,
    ) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(tex) = self.assets.graphics.sprite_texture_ref(id, frame) {
                let uvs8 = self.assets.graphics.texture_uvs(tex, None);
                let uvs = [
                    [uvs8[0], uvs8[1]],
                    [uvs8[2], uvs8[1]],
                    [uvs8[2], uvs8[3]],
                    [uvs8[0], uvs8[3]],
                ];
                let c = Color::WHITE.rgba(alpha);
                if let Some(batch) = self.build_gpu_quad_batch(corners, uvs, [c; 4], Some(tex)) {
                    if self.dispatch_gpu_batch(batch) {
                        return Ok(());
                    }
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_sprite_pos_shaded(target, id, frame, corners, alpha, shader)
        })
    }

    pub fn paint_clear(&mut self, color: Color, alpha: f64) {
        if self.render.gpu_recording {
            let (target_id, target_size) = self.active_gpu_target_info();
            let c = color.rgba(alpha);
            self.render.gpu_frame.push_clear(
                target_id,
                target_size,
                [
                    f32::from(c[0]) / 255.0,
                    f32::from(c[1]) / 255.0,
                    f32::from(c[2]) / 255.0,
                    f32::from(c[3]) / 255.0,
                ],
                true,
            );
        }
        if let Some(canvas) = self.canvas_target() {
            canvas.clear(color, alpha);
        }
    }

    pub fn paint_circle_filled(
        &mut self,
        center: [f64; 2],
        radius: f64,
        colors: [[u8; 4]; 2],
    ) -> Result<()> {
        if !radius.is_finite() || radius < 0.0 {
            return Ok(());
        }
        if self.needs_gpu_batch() && radius > 0.0 {
            let (target_id, target_size) = self.active_gpu_target_info();
            if let Some(canvas) = self.active_canvas_ref() {
                let viewport = [0.0, 0.0, target_size.0 as f32, target_size.1 as f32];
                let clip = canvas.clip_rect();
                let scissor = if clip[0] > 0
                    || clip[1] > 0
                    || clip[2] < target_size.0 as i32
                    || clip[3] < target_size.1 as i32
                {
                    let x = clip[0].max(0) as u32;
                    let y = clip[1].max(0) as u32;
                    let w = (clip[2] - clip[0]).max(1) as u32;
                    let h = (clip[3] - clip[1]).max(1) as u32;
                    Some([x, y, w, h])
                } else {
                    None
                };
                let (world, view, proj) = if canvas.has_matrices_3d() {
                    let cam_mats = self
                        .render
                        .cameras
                        .get(&self.render.active_camera)
                        .map(|c| (c.view_matrix, c.projection_matrix))
                        .unwrap_or((None, None));
                    let w = crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[2]);
                    let v = crate::gpu_cmd::f64_mat_to_f32(
                        &cam_mats.0.unwrap_or(self.render.matrices[0]),
                    );
                    let p = if let Some(pm) = cam_mats.1 {
                        crate::gpu_cmd::f64_mat_to_f32(&pm)
                    } else if self.render.matrices[1] != crate::render_state::IDENTITY_MATRIX {
                        crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[1])
                    } else {
                        crate::gpu_cmd::projection_2d_to_mat4(
                            canvas.projection_forward(),
                            target_size.0,
                            target_size.1,
                        )
                    };
                    (w, v, p)
                } else {
                    (
                        crate::gpu_cmd::identity_f32(),
                        crate::gpu_cmd::identity_f32(),
                        crate::gpu_cmd::projection_2d_to_mat4(
                            canvas.projection_forward(),
                            target_size.0,
                            target_size.1,
                        ),
                    )
                };
                let steps = (self.circle_precision.clamp(4, 64) as usize).max(if radius >= 64.0 {
                    48
                } else {
                    24
                });
                let c0 = [
                    f32::from(colors[0][0]) / 255.0,
                    f32::from(colors[0][1]) / 255.0,
                    f32::from(colors[0][2]) / 255.0,
                    f32::from(colors[0][3]) / 255.0,
                ];
                let c1 = [
                    f32::from(colors[1][0]) / 255.0,
                    f32::from(colors[1][1]) / 255.0,
                    f32::from(colors[1][2]) / 255.0,
                    f32::from(colors[1][3]) / 255.0,
                ];
                let center_v = crate::gpu_cmd::GpuVertex {
                    pos: [center[0] as f32, center[1] as f32, 0.0],
                    uv: [0.5, 0.5],
                    color: c0,
                    normal: [0.0, 0.0, 1.0],
                };
                let mut vertices = Vec::with_capacity(steps * 3);
                let step_angle = std::f64::consts::TAU / steps as f64;
                for i in 0..steps {
                    let a0 = step_angle * i as f64;
                    let a1 = step_angle * ((i + 1) % steps) as f64;
                    let (s0, cos0) = a0.sin_cos();
                    let (s1, cos1) = a1.sin_cos();
                    let v0 = crate::gpu_cmd::GpuVertex {
                        pos: [
                            (center[0] + cos0 * radius) as f32,
                            (center[1] + s0 * radius) as f32,
                            0.0,
                        ],
                        uv: [(0.5 + 0.5 * cos0) as f32, (0.5 + 0.5 * s0) as f32],
                        color: c1,
                        normal: [0.0, 0.0, 1.0],
                    };
                    let v1 = crate::gpu_cmd::GpuVertex {
                        pos: [
                            (center[0] + cos1 * radius) as f32,
                            (center[1] + s1 * radius) as f32,
                            0.0,
                        ],
                        uv: [(0.5 + 0.5 * cos1) as f32, (0.5 + 0.5 * s1) as f32],
                        color: c1,
                        normal: [0.0, 0.0, 1.0],
                    };
                    vertices.push(center_v);
                    vertices.push(v0);
                    vertices.push(v1);
                }
                let batch = self.finalize_gpu_batch(
                    target_id,
                    target_size,
                    viewport,
                    scissor,
                    world,
                    view,
                    proj,
                    None,
                    crate::gpu_cmd::GpuTopology::TriangleList,
                    vertices,
                    Vec::new(),
                );
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        if let Some(canvas) = self.canvas_target() {
            canvas.circle_color(center, radius, false, colors);
        }
        Ok(())
    }

    pub fn paint_rectangle_filled(&mut self, lo: [f64; 2], hi: [f64; 2], colors: [[u8; 4]; 4]) -> Result<()> {
        if self.needs_gpu_batch() {
            let corners = [
                [lo[0], lo[1]],
                [hi[0], lo[1]],
                [hi[0], hi[1]],
                [lo[0], hi[1]],
            ];
            let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            if let Some(batch) = self.build_gpu_quad_batch(corners, uvs, colors, None) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        if self.render.current_shader >= 0 && colors[0] == colors[1] && colors[0] == colors[2] && colors[0] == colors[3] {
            let color = Color(
                u32::from(colors[0][0])
                    | (u32::from(colors[0][1]) << 8)
                    | (u32::from(colors[0][2]) << 16),
            );
            let alpha = f64::from(colors[0][3]) / 255.0;
            self.draw_with(|_, canvas, shader| {
                if let Some(sh) = shader {
                    canvas.rectangle_shaded(lo, hi, false, color, alpha, sh);
                } else {
                    canvas.rectangle(lo, hi, false, color, alpha);
                }
                Ok(())
            })?;
        } else if let Some(canvas) = self.canvas_target() {
            if colors[0] == colors[1] && colors[0] == colors[2] && colors[0] == colors[3] {
                let color = Color(
                    u32::from(colors[0][0])
                        | (u32::from(colors[0][1]) << 8)
                        | (u32::from(colors[0][2]) << 16),
                );
                let alpha = f64::from(colors[0][3]) / 255.0;
                canvas.rectangle(lo, hi, false, color, alpha);
            } else {
                canvas.rectangle_color(lo, hi, colors, false);
            }
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn can_compile_gpu_shader(&mut self, shader_id: i32) -> bool {
        #[cfg(feature = "gpu")]
        {
            if shader_id < 0 {
                return false;
            }
            let Some(raw) = self.assets.shader_sources.get(shader_id as usize) else {
                return false;
            };
            let (Some(vs), Some(fs)) = (raw.best_vertex(), raw.best_fragment()) else {
                return false;
            };
            if let Some(exec) = self.gpu_shader_exec.as_mut() {
                return exec.can_compile_shader(shader_id, &self.assets.shader_sources);
            }
            crate::shader_transpiler::transpile_gm_shader(&raw.name, vs, fs).is_ok()
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = shader_id;
            false
        }
    }

    #[inline]
    fn uses_gpu_custom_shader(&self) -> bool {
        #[cfg(feature = "gpu")]
        {
            let sid = self.render.current_shader;
            if sid < 0 {
                return false;
            }
            let Some(raw) = self.assets.shader_sources.get(sid as usize) else {
                return false;
            };
            if raw.best_vertex().is_none() || raw.best_fragment().is_none() {
                return false;
            }
            if self.force_gpu_shaders {
                return true;
            }
            self.assets
                .shader_names
                .get(sid as usize)
                .is_none_or(|name| !crate::shaders::is_shader_supported(name))
        }
        #[cfg(not(feature = "gpu"))]
        {
            false
        }
    }

    #[inline]
    fn needs_gpu_batch(&self) -> bool {
        self.render.gpu_recording || self.uses_gpu_custom_shader()
    }

    fn active_gpu_target_info(&self) -> (i32, (u32, u32)) {
        let target_id = if self.render.has_target() {
            self.render.target_id().max(0)
        } else {
            0
        };
        let target_size = if target_id > 0 {
            self.render
                .surface(target_id)
                .map(Canvas::dimensions)
                .unwrap_or((640, 480))
        } else if self.drawing_to_window {
            self.presented
                .as_ref()
                .map(Canvas::dimensions)
                .unwrap_or((640, 480))
        } else {
            self.canvas
                .as_ref()
                .map(Canvas::dimensions)
                .unwrap_or((640, 480))
        };
        (target_id, target_size)
    }

    fn active_canvas_ref(&self) -> Option<&Canvas> {
        if self.render.has_target() && self.render.target_id() > 0 {
            self.render.surface(self.render.target_id())
        } else if self.drawing_to_window {
            self.presented.as_ref()
        } else {
            self.canvas.as_ref()
        }
    }

    fn build_gpu_quad_batch(
        &self,
        corners: [[f64; 2]; 4],
        uvs: [[f64; 2]; 4],
        colors: [[u8; 4]; 4],
        texture: Option<TextureRef>,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        let (target_id, target_size) = self.active_gpu_target_info();
        let canvas = self.active_canvas_ref()?;
        let viewport = [0.0, 0.0, target_size.0 as f32, target_size.1 as f32];
        let clip = canvas.clip_rect();
        let scissor = if clip[0] > 0
            || clip[1] > 0
            || clip[2] < target_size.0 as i32
            || clip[3] < target_size.1 as i32
        {
            let x = clip[0].max(0) as u32;
            let y = clip[1].max(0) as u32;
            let w = (clip[2] - clip[0]).max(1) as u32;
            let h = (clip[3] - clip[1]).max(1) as u32;
            Some([x, y, w, h])
        } else {
            None
        };
        let (world, view, proj) = if canvas.has_matrices_3d() {
            let cam_mats = self
                .render
                .cameras
                .get(&self.render.active_camera)
                .map(|c| (c.view_matrix, c.projection_matrix))
                .unwrap_or((None, None));
            let w = crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[2]);
            let v = crate::gpu_cmd::f64_mat_to_f32(&cam_mats.0.unwrap_or(self.render.matrices[0]));
            let p = if let Some(pm) = cam_mats.1 {
                crate::gpu_cmd::f64_mat_to_f32(&pm)
            } else if self.render.matrices[1] != crate::render_state::IDENTITY_MATRIX {
                crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[1])
            } else {
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                )
            };
            (w, v, p)
        } else {
            (
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                ),
            )
        };
        let to_v = |idx: usize| crate::gpu_cmd::GpuVertex {
            pos: [corners[idx][0] as f32, corners[idx][1] as f32, 0.0],
            uv: [uvs[idx][0] as f32, uvs[idx][1] as f32],
            color: [
                f32::from(colors[idx][0]) / 255.0,
                f32::from(colors[idx][1]) / 255.0,
                f32::from(colors[idx][2]) / 255.0,
                f32::from(colors[idx][3]) / 255.0,
            ],
            normal: [0.0, 0.0, 1.0],
        };
        let vertices = vec![to_v(0), to_v(1), to_v(2), to_v(0), to_v(2), to_v(3)];
        Some(self.finalize_gpu_batch(
            target_id,
            target_size,
            viewport,
            scissor,
            world,
            view,
            proj,
            texture,
            crate::gpu_cmd::GpuTopology::TriangleList,
            vertices,
            Vec::new(),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_gpu_batch(
        &self,
        target_surface: i32,
        target_size: (u32, u32),
        viewport: [f32; 4],
        scissor: Option<[u32; 4]>,
        world: [f32; 16],
        view: [f32; 16],
        proj: [f32; 16],
        texture: Option<TextureRef>,
        topology: crate::gpu_cmd::GpuTopology,
        vertices: Vec<crate::gpu_cmd::GpuVertex>,
        indices: Vec<u32>,
    ) -> crate::gpu_cmd::GpuDrawBatch {
        let raster = self.render.raster_for_draw();
        let shader_id = self.render.current_shader;
        let uniforms = if shader_id >= 0 {
            self.render.shader_uniforms_for(shader_id)
        } else {
            Vec::new()
        };
        let extra_samplers = if shader_id >= 0 {
            self.render.shader_samplers_for(shader_id)
        } else {
            Vec::new()
        };
        let (fog_enabled, fog_color, fog_start, fog_rcp_range) =
            if let Some(fog) = self.render.fog.filter(|f| f.enabled) {
                let c = fog.color.rgba(1.0);
                let range = (fog.end - fog.start) as f32;
                (
                    true,
                    [
                        f32::from(c[0]) / 255.0,
                        f32::from(c[1]) / 255.0,
                        f32::from(c[2]) / 255.0,
                        1.0,
                    ],
                    fog.start as f32,
                    if range.abs() < 1e-6 { 1.0 } else { 1.0 / range },
                )
            } else {
                (false, [0.0; 4], 0.0, 0.0)
            };
        crate::gpu_cmd::GpuDrawBatch {
            target_surface,
            target_size,
            viewport,
            scissor,
            world,
            view,
            proj,
            shader_id,
            uniforms,
            extra_samplers,
            texture,
            linear: raster.linear,
            repeat: raster.repeat,
            fog_enabled,
            fog_color,
            fog_start,
            fog_rcp_range,
            alpha_test: raster.alpha_test,
            alpha_ref: f32::from(raster.alpha_ref) / 255.0,
            state: crate::gpu_cmd::GpuPipelineState::from(raster),
            topology,
            vertices,
            indices,
        }
    }

    fn build_sprite_gpu_batch(
        &self,
        style: &SpriteDraw,
        dest_size: Option<[f64; 2]>,
        part: Option<[f64; 4]>,
        background: bool,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        if style.id < 0
            || style.scale.contains(&0.0)
            || !style.scale.iter().all(|n| n.is_finite())
        {
            return None;
        }
        let graphics = &self.assets.graphics;
        let (tex, local_rect, uvs, origin, scale) = if background {
            let bg = graphics.background(style.id)?;
            let page = graphics.page_item(bg.page)?;
            let item = if let Some(rect) = part {
                crate::graphics::page_region(page, rect)?
            } else {
                *page
            };
            let (tw, th) = graphics.texture_page_dimensions(item.texture)?;
            let (tw, th) = (tw.max(1) as f64, th.max(1) as f64);
            let u0 = item.source[0] / tw;
            let v0 = item.source[1] / th;
            let u1 = (item.source[0] + item.source[2]) / tw;
            let v1 = (item.source[1] + item.source[3]) / th;
            (
                TextureRef::PageItem(bg.page),
                item.target,
                [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                [0.0, 0.0],
                style.scale,
            )
        } else {
            let sprite = graphics.sprite(style.id)?;
            // Let nine-slice sprites use the existing CPU path when scaled.
            if sprite.nineslice.as_ref().is_some_and(|ns| ns.enabled)
                && (dest_size.is_some() || style.scale != [1.0, 1.0])
            {
                return None;
            }
            let (scale, origin, effective_part) = if let Some(ds) = dest_size {
                let [w, h] = sprite.size.map(f64::from);
                if w <= 0.0 || h <= 0.0 {
                    return None;
                }
                ([ds[0] / w, ds[1] / h], [0.0, 0.0], Some([0.0, 0.0, w, h]))
            } else if part.is_some() {
                (style.scale, [0.0, 0.0], part)
            } else {
                (style.scale, sprite.origin, None)
            };
            if let Some(frames) = graphics.dynamic_sprite_frames(style.id) {
                if frames.is_empty() {
                    return None;
                }
                let (fw, fh) = frames[0].dimensions();
                let (fw, fh) = (f64::from(fw.max(1)), f64::from(fh.max(1)));
                let [sx, sy, sw, sh] = effective_part.unwrap_or([0.0, 0.0, fw, fh]);
                let u0 = sx / fw;
                let v0 = sy / fh;
                let u1 = (sx + sw) / fw;
                let v1 = (sy + sh) / fh;
                (
                    TextureRef::DynamicSprite(style.id),
                    [0.0, 0.0, sw, sh],
                    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                    origin,
                    scale,
                )
            } else {
                let tex = graphics.sprite_texture_ref(style.id, style.frame)?;
                let TextureRef::PageItem(ptr) = tex else {
                    return None;
                };
                let page = graphics.page_item(ptr)?;
                let item = if let Some(rect) = effective_part {
                    crate::graphics::page_region(page, rect)?
                } else {
                    *page
                };
                let (tw, th) = graphics.texture_page_dimensions(item.texture)?;
                let (tw, th) = (tw.max(1) as f64, th.max(1) as f64);
                let u0 = item.source[0] / tw;
                let v0 = item.source[1] / th;
                let u1 = (item.source[0] + item.source[2]) / tw;
                let v1 = (item.source[1] + item.source[3]) / th;
                (
                    tex,
                    item.target,
                    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                    origin,
                    scale,
                )
            }
        };

        let [dx, dy, dw, dh] = local_rect;
        if dw <= 0.0 || dh <= 0.0 {
            return None;
        }
        let lx0 = (dx - origin[0]) * scale[0];
        let lx1 = (dx + dw - origin[0]) * scale[0];
        let ly0 = (dy - origin[1]) * scale[1];
        let ly1 = (dy + dh - origin[1]) * scale[1];
        let [px, py] = style.position;
        let corners = if style.angle == 0.0 {
            [[px + lx0, py + ly0], [px + lx1, py + ly0], [px + lx1, py + ly1], [px + lx0, py + ly1]]
        } else {
            let (sin, cos) = style.angle.to_radians().sin_cos();
            let rot = |lx: f64, ly: f64| [px + lx * cos + ly * sin, py - lx * sin + ly * cos];
            [rot(lx0, ly0), rot(lx1, ly0), rot(lx1, ly1), rot(lx0, ly1)]
        };
        let colors = if let Some(grad) = style.gradient {
            grad.colors.map(|c| c.rgba(style.alpha))
        } else {
            [style.blend.rgba(style.alpha); 4]
        };
        self.build_gpu_quad_batch(corners, uvs, colors, Some(tex))
    }

    fn build_surface_gpu_batch(
        &self,
        surf_id: i32,
        style: &SpriteDraw,
        part: Option<[f64; 4]>,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        let (sw, sh) = self.surface(surf_id).map(Canvas::dimensions)?;
        let (sw, sh) = (f64::from(sw.max(1)), f64::from(sh.max(1)));
        let [rx, ry, rw, rh] = part.unwrap_or([0.0, 0.0, sw, sh]);
        if rw <= 0.0 || rh <= 0.0 {
            return None;
        }
        let u0 = rx / sw;
        let v0 = ry / sh;
        let u1 = (rx + rw) / sw;
        let v1 = (ry + rh) / sh;
        let lx0 = 0.0;
        let lx1 = rw * style.scale[0];
        let ly0 = 0.0;
        let ly1 = rh * style.scale[1];
        let [px, py] = style.position;
        let corners = if style.angle == 0.0 {
            [[px + lx0, py + ly0], [px + lx1, py + ly0], [px + lx1, py + ly1], [px + lx0, py + ly1]]
        } else {
            let (sin, cos) = style.angle.to_radians().sin_cos();
            let rot = |lx: f64, ly: f64| [px + lx * cos + ly * sin, py - lx * sin + ly * cos];
            [rot(lx0, ly0), rot(lx1, ly0), rot(lx1, ly1), rot(lx0, ly1)]
        };
        let colors = if let Some(grad) = style.gradient {
            grad.colors.map(|c| c.rgba(style.alpha))
        } else {
            [style.blend.rgba(style.alpha); 4]
        };
        self.build_gpu_quad_batch(
            corners,
            [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
            colors,
            Some(TextureRef::Surface(surf_id)),
        )
    }

    /// Dispatches a GPU draw batch: records it into `gpu_frame` if `gpu_recording` is enabled,
    /// and executes it immediately on the GPU into the target `Canvas` if an auto-transpiled
    /// custom shader is active (returning `true` if the CPU draw should be skipped).
    fn dispatch_gpu_batch(&mut self, batch: crate::gpu_cmd::GpuDrawBatch) -> bool {
        if self.render.gpu_recording {
            self.render.gpu_frame.push_draw(batch.clone());
        }
        #[cfg(feature = "gpu")]
        {
            if !self.uses_gpu_custom_shader() {
                return false;
            }
            if self.gpu_shader_exec.is_none() && !self.gpu_shader_init_attempted {
                self.gpu_shader_init_attempted = true;
                self.gpu_shader_exec = crate::gpu::GpuShaderExecutor::new_headless();
            }
            let Some(mut exec) = self.gpu_shader_exec.take() else {
                return false;
            };
            let ok = if self.render.has_target() && self.render.target_id() > 0 {
                let tid = self.render.target_id();
                if let Some(mut dest) = self.render.take_surface(tid) {
                    let app_canvas = self.canvas.as_ref();
                    let render_ref = &self.render;
                    let lookup = |sid: i32| {
                        if sid == 0 && render_ref.application_surface_enabled {
                            app_canvas
                        } else {
                            render_ref.surface(sid)
                        }
                    };
                    let ok = exec.draw_batch_into_canvas(
                        &batch,
                        &mut dest,
                        &self.assets.graphics,
                        &lookup,
                        &self.assets.shader_sources,
                    );
                    self.render.restore_surface(tid, dest);
                    ok
                } else {
                    false
                }
            } else if self.drawing_to_window {
                if let Some(dest) = self.presented.as_mut() {
                    let app_canvas = self.canvas.as_ref();
                    let render_ref = &self.render;
                    let lookup = |sid: i32| {
                        if sid == 0 && render_ref.application_surface_enabled {
                            app_canvas
                        } else {
                            render_ref.surface(sid)
                        }
                    };
                    exec.draw_batch_into_canvas(
                        &batch,
                        dest,
                        &self.assets.graphics,
                        &lookup,
                        &self.assets.shader_sources,
                    )
                } else {
                    false
                }
            } else if let Some(dest) = self.canvas.as_mut() {
                let render_ref = &self.render;
                let lookup = |sid: i32| {
                    if sid == 0 {
                        None
                    } else {
                        render_ref.surface(sid)
                    }
                };
                exec.draw_batch_into_canvas(
                    &batch,
                    dest,
                    &self.assets.graphics,
                    &lookup,
                    &self.assets.shader_sources,
                )
            } else {
                false
            };
            self.gpu_shader_exec = Some(exec);
            ok
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = batch;
            false
        }
    }

    pub fn draw_primitives(
        &mut self,
        kind: i32,
        vertices: &[PrimitiveVertex],
        texture: Option<TextureRef>,
        use_subregion: bool,
    ) -> Result<()> {
        if vertices.is_empty() {
            return Ok(());
        }
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_gpu_primitives_batch(kind, vertices, texture) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        let shader = crate::shaders::prepare_shader(
            &self.assets.graphics,
            &self.assets.shader_names,
            &self.render,
            self.canvas.as_ref(),
        );
        let surface_copy = match texture {
            Some(TextureRef::Surface(surf_id)) => self.surface(surf_id).map(|s| {
                let (w, h) = s.dimensions();
                (w, h, s.pixels().to_vec())
            }),
            _ => None,
        };
        let screen = if self.drawing_to_window {
            &mut self.presented
        } else {
            &mut self.canvas
        };
        let Some(target) = self.render.draw_target(screen.as_mut()) else {
            return Ok(());
        };
        match texture {
            None => target.draw_primitives_shaded(kind, vertices, None, shader.as_ref()),
            Some(TextureRef::Surface(_)) => {
                if let Some((w, h, pixels)) = &surface_copy {
                    let view = crate::graphics::ImageView {
                        width: *w as usize,
                        height: *h as usize,
                        rgba: pixels,
                    };
                    target.draw_primitives_shaded(
                        kind,
                        vertices,
                        Some((view, [0.0, 0.0, f64::from(*w), f64::from(*h)])),
                        shader.as_ref(),
                    );
                } else {
                    target.draw_primitives_shaded(kind, vertices, None, shader.as_ref());
                }
            }
            Some(tex) => {
                let resolved =
                    self.assets
                        .graphics
                        .resolve_texture_image(tex, None, use_subregion)?;
                target.draw_primitives_shaded(kind, vertices, resolved, shader.as_ref());
            }
        }
        Ok(())
    }

    fn build_gpu_primitives_batch(
        &self,
        kind: i32,
        vertices: &[PrimitiveVertex],
        texture: Option<TextureRef>,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        let (target_id, target_size) = self.active_gpu_target_info();
        let canvas = self.active_canvas_ref()?;
        let viewport = [0.0, 0.0, target_size.0 as f32, target_size.1 as f32];
        let clip = canvas.clip_rect();
        let scissor = if clip[0] > 0
            || clip[1] > 0
            || clip[2] < target_size.0 as i32
            || clip[3] < target_size.1 as i32
        {
            Some([
                clip[0].max(0) as u32,
                clip[1].max(0) as u32,
                (clip[2] - clip[0]).max(1) as u32,
                (clip[3] - clip[1]).max(1) as u32,
            ])
        } else {
            None
        };
        let (world, view, proj) = if canvas.has_matrices_3d() {
            let world = crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[2]);
            let cam_mats = self
                .render
                .cameras
                .get(&self.render.active_camera)
                .map(|c| (c.view_matrix, c.projection_matrix))
                .unwrap_or((None, None));
            let view =
                crate::gpu_cmd::f64_mat_to_f32(&cam_mats.0.unwrap_or(self.render.matrices[0]));
            let proj = if let Some(p) = cam_mats.1 {
                crate::gpu_cmd::f64_mat_to_f32(&p)
            } else if self.render.matrices[1] != crate::render_state::IDENTITY_MATRIX {
                crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[1])
            } else {
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                )
            };
            (world, view, proj)
        } else {
            (
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                ),
            )
        };

        let gpu_verts: Vec<crate::gpu_cmd::GpuVertex> = vertices
            .iter()
            .map(|v| crate::gpu_cmd::GpuVertex {
                pos: [v.position[0] as f32, v.position[1] as f32, v.position[2] as f32],
                uv: [v.uv[0] as f32, v.uv[1] as f32],
                color: [
                    f32::from(v.color[0]) / 255.0,
                    f32::from(v.color[1]) / 255.0,
                    f32::from(v.color[2]) / 255.0,
                    f32::from(v.color[3]) / 255.0,
                ],
                normal: [v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32],
            })
            .collect();
        if gpu_verts.is_empty() {
            return None;
        }
        let mut indices = Vec::new();
        let topology = if kind == 6 && gpu_verts.len() >= 3 {
            for i in 1..(gpu_verts.len() - 1) {
                indices.push(0);
                indices.push(i as u32);
                indices.push((i + 1) as u32);
            }
            crate::gpu_cmd::GpuTopology::TriangleList
        } else {
            crate::gpu_cmd::GpuTopology::from_gm_primitive(kind)
        };
        Some(self.finalize_gpu_batch(
            target_id,
            target_size,
            viewport,
            scissor,
            world,
            view,
            proj,
            texture,
            topology,
            gpu_verts,
            indices,
        ))
    }

    pub fn create_audio_bus(&mut self) -> Value {
        let id = self.next_audio_bus;
        self.next_audio_bus = self.next_audio_bus.saturating_add(1);
        let bus = make_audio_bus_struct(id);
        self.audio_buses.insert(id, bus.clone());
        bus
    }

    pub fn audio_bus_id(val: &Value) -> i32 {
        match val {
            Value::Struct(s) => s
                .borrow()
                .get("__bus_id")
                .map(Value::id)
                .unwrap_or(0)
                .max(0),
            Value::Int(i) => (*i).max(0),
            Value::Real(r) => (*r as i32).max(0),
            _ => 0,
        }
    }

    pub fn audio_bus_value(&self, id: i32) -> Value {
        self.audio_buses
            .get(&id)
            .or_else(|| self.audio_buses.get(&0))
            .cloned()
            .unwrap_or_else(|| make_audio_bus_struct(0))
    }

    pub fn sync_audio_buses(&mut self) {
        let mut updates = Vec::with_capacity(self.audio_buses.len());
        for (&bus_id, bus_val) in &self.audio_buses {
            let Value::Struct(s) = bus_val else {
                continue;
            };
            let b = s.borrow();
            let gain = b
                .get("gain")
                .map(|v| v.real() as f32)
                .filter(|g| g.is_finite())
                .unwrap_or(1.0)
                .max(0.0);
            let bypass = b.get("bypass").is_some_and(Value::truth);
            let mut effects = [None; 8];
            if let Some(Value::Array(arr)) = b.get("effects") {
                let items = arr.borrow();
                for (slot, item) in items.iter().take(8).enumerate() {
                    effects[slot] = parse_audio_effect_struct(item);
                }
            }
            updates.push((
                bus_id,
                crate::audio::AudioBusConfig {
                    gain,
                    bypass,
                    effects,
                },
            ));
        }
        for (bus_id, cfg) in updates {
            self.audio.sync_bus(bus_id, cfg);
        }
    }

    pub fn paint_text(&mut self, text: &str, position: [f64; 2], layout: [f64; 2]) -> Result<()> {
        self.paint_text_at(text, layout, default_sprite_draw(position))
    }

    pub fn paint_text_at(
        &mut self,
        text: &str,
        layout: [f64; 2],
        placement: SpriteDraw,
    ) -> Result<()> {
        let style = crate::fonts::TextStyle {
            color: self.color,
            alpha: if placement.gradient.is_some() {
                placement.alpha
            } else {
                self.alpha
            },
            ..self.text_style
        };
        self.draw_with(|graphics, target, shader| {
            graphics.draw_text_shaded(target, text, placement, style, layout, shader)
        })
    }

    pub fn canvas_target(&mut self) -> Option<&mut Canvas> {
        let screen = if self.drawing_to_window {
            &mut self.presented
        } else {
            &mut self.canvas
        };
        self.render.draw_target(screen.as_mut())
    }

    pub fn surface(&self, id: i32) -> Option<&Canvas> {
        if id == 0 && self.render.application_surface_enabled {
            self.canvas.as_ref()
        } else {
            self.render.surface(id)
        }
    }

    pub fn surface_mut(&mut self, id: i32) -> Option<&mut Canvas> {
        if id == 0 && self.render.application_surface_enabled {
            self.canvas.as_mut()
        } else {
            self.render.surface_mut(id)
        }
    }

    pub fn surface_draw(
        &mut self,
        id: i32,
        style: SpriteDraw,
        part: Option<[f64; 4]>,
    ) -> Result<()> {
        if self.needs_gpu_batch() {
            let valid_source = if id == 0 {
                self.render.application_surface_enabled
                    && (self.drawing_to_window || self.render.has_target())
            } else {
                self.render.target_id() != id
            };
            if valid_source {
                if let Some(batch) = self.build_surface_gpu_batch(id, &style, part) {
                    if self.dispatch_gpu_batch(batch) {
                        return Ok(());
                    }
                }
            }
        }
        let shader = crate::shaders::prepare_shader(
            &self.assets.graphics,
            &self.assets.shader_names,
            &self.render,
            self.canvas.as_ref(),
        );
        if id == 0 {
            if !self.render.application_surface_enabled
                || !(self.drawing_to_window || self.render.has_target())
            {
                return Ok(());
            }
            let target = self.render.draw_target(self.presented.as_mut());
            if let (Some(source), Some(target)) = (&self.canvas, target) {
                if let Some(part) = part {
                    target.draw_canvas_part_shaded(source, part, &style, shader.as_ref());
                } else {
                    target.draw_canvas_shaded(source, &style, shader.as_ref());
                }
            }
        } else {
            let screen = if self.drawing_to_window {
                &mut self.presented
            } else {
                &mut self.canvas
            };
            self.render
                .surface_draw(screen.as_mut(), id, style, part, shader.as_ref())?;
        }
        Ok(())
    }

    pub fn surface_draw_tiled(&mut self, id: i32, mut style: SpriteDraw) -> Result<()> {
        let Some((sw, sh)) = self.surface(id).map(Canvas::dimensions) else {
            return Ok(());
        };
        let step = [
            (f64::from(sw) * style.scale[0]).abs(),
            (f64::from(sh) * style.scale[1]).abs(),
        ];
        if step.iter().any(|&v| v <= 0.0 || !v.is_finite()) {
            return Ok(());
        }
        let visible = self
            .canvas_target()
            .map(|c| c.visible_rect())
            .unwrap_or([0.0, 0.0, f64::from(sw), f64::from(sh)]);
        let start = [
            visible[0] + (style.position[0] - visible[0]).rem_euclid(step[0]) - step[0],
            visible[1] + (style.position[1] - visible[1]).rem_euclid(step[1]) - step[1],
        ];
        let nx = ((visible[2] / step[0]).ceil() as usize).min(256) + 2;
        let ny = ((visible[3] / step[1]).ceil() as usize).min(256) + 2;
        for y in 0..ny {
            for x in 0..nx {
                style.position = [
                    start[0] + x as f64 * step[0],
                    start[1] + y as f64 * step[1],
                ];
                self.surface_draw(id, style.clone(), None)?;
            }
        }
        Ok(())
    }

    pub fn gui_dimensions(&self, window: (u32, u32)) -> [f64; 2] {
        let [sx, sy, _, _] = self.gui_transform;
        let size = match self.gui_size {
            Some(size) => std::array::from_fn(|i| {
                if size[i] < 0 {
                    [window.0, window.1][i]
                } else {
                    size[i].max(1) as u32
                }
            }),
            None => {
                let (w, h) = self
                    .canvas
                    .as_ref()
                    .map(Canvas::dimensions)
                    .or(self.render.application_size)
                    .filter(|_| self.render.application_surface_enabled)
                    .unwrap_or(window);
                [w, h]
            }
        };
        [f64::from(size[0]) / sx, f64::from(size[1]) / sy]
    }

    fn start_frame(&mut self, window: (u32, u32), surface: (u32, u32)) -> Result<()> {
        if self.presented.as_ref().map(Canvas::dimensions) != Some(window) {
            self.presented = Some(Canvas::new(window.0, window.1)?);
        }
        if self.render.application_surface_enabled {
            if self.canvas.as_ref().map(Canvas::dimensions) != Some(surface) {
                self.canvas = Some(Canvas::new(surface.0, surface.1)?);
            }
        } else {
            self.canvas = None;
        }
        let preserve = self.room_asset().is_some_and(|room| room.preserve_display);
        let overwritten_by_scene = self.render.application_surface_enabled
            && self.render.application_surface_draw
            && window == surface;
        let target = self.presented.as_mut().unwrap();
        target.reset_projection();
        if !preserve && !overwritten_by_scene {
            target.clear(Color::BLACK, 1.0);
        }
        self.drawing_to_window = true;
        Ok(())
    }

    fn finish_scene(&mut self) {
        self.render.reset_targets();
        self.drawing_to_window = true;
        if let Some(target) = self.presented.as_mut() {
            target.reset_projection();
            if self.render.application_surface_draw {
                if let Some(scene) = self.canvas.as_ref() {
                    target.blit_fit(scene);
                }
            }
        }
    }

    fn begin_gui(&mut self) {
        self.render.reset_targets();
        if let Some(size) = self.presented.as_ref().map(Canvas::dimensions) {
            let [w, h] = self.gui_dimensions(size);
            let [_, _, x, y] = self.gui_transform;
            let window = [0.0, 0.0, f64::from(size.0), f64::from(size.1)];
            let rect = [x, y, window[2], window[3]];
            let canvas = self.presented.as_mut().unwrap();
            canvas.set_projection(Projection::view([0.0, 0.0, w, h], rect, 0.0), window);
        }
    }

    #[inline]
    fn instance_depth(&self, instance: &Instance) -> f64 {
        let id = instance.layer;
        if id >= 0 {
            if let Some(layer) = self.layers.iter().find(|layer| layer.id == id) {
                return f64::from(layer.depth);
            }
        }
        instance.depth
    }

    pub fn paint_instance(&mut self, id: i32) -> Result<()> {
        let Some(instance) = self.instances.get(&id) else {
            return Ok(());
        };
        let draw = SpriteDraw {
            id: instance.sprite_index,
            frame: instance.image_index,
            position: [instance.x, instance.y],
            scale: [instance.image_xscale, instance.image_yscale],
            angle: instance.image_angle,
            blend: Color(instance.image_blend),
            alpha: instance.image_alpha,
            gradient: None,
        };
        self.paint_sprite(draw)
    }

    fn view_value(&self, name: &str, index: usize) -> Option<Value> {
        if let Some(Value::Array(values)) = self.variables.get(name) {
            values.borrow().get(index).cloned()
        } else {
            None
        }
    }

    pub fn view_camera(&self, index: usize) -> i32 {
        self.view_value("view_camera", index)
            .map(|v| v.id())
            .unwrap_or(-1)
    }

    pub fn set_view_camera(&mut self, index: usize, camera: i32) -> Result<()> {
        if index >= 8 {
            return Err(Error::new("invalid view index"));
        }
        let cameras = self
            .variables
            .entry(Arc::from("view_camera"))
            .or_insert_with(|| Value::array(vec![Value::Int(-1); 8]));
        crate::vm::array_set(cameras, index, Value::Int(camera))?;
        self.sync_camera_to_views(camera);
        Ok(())
    }

    fn view_enabled(&self, room: &Room) -> bool {
        self.variables
            .get("view_enabled")
            .map(Value::truth)
            .unwrap_or(room.views_enabled)
    }

    fn visible_viewports(&self) -> Vec<ActiveView> {
        let Some(room) = self.room_asset() else {
            return Vec::new();
        };
        if !self.view_enabled(room) {
            let rect = [
                0.0,
                0.0,
                f64::from(room.width.max(1)),
                f64::from(room.height.max(1)),
            ];
            return vec![ActiveView {
                index: 0,
                rect,
                port: rect,
                angle: 0.0,
            }];
        }
        (0..8)
            .filter_map(|index| {
                let view = room.views.get(index).copied().unwrap_or_default();
                let visible = self
                    .view_value("view_visible", index)
                    .map(|v| v.truth())
                    .unwrap_or(view.visible);
                if !visible {
                    return None;
                }
                let base = [view.x, view.y, view.width, view.height].map(f64::from);
                let camera = self.render.cameras.get(&self.view_camera(index));
                let mut rect = camera
                    .filter(|camera| camera.width > 0.0 && camera.height > 0.0)
                    .map(|camera| [camera.x, camera.y, camera.width, camera.height])
                    .unwrap_or(base);
                for (i, name) in ["view_xview", "view_yview", "view_wview", "view_hview"]
                    .iter()
                    .enumerate()
                {
                    if let Some(legacy) = self
                        .view_value(name, index)
                        .map(|v| v.real())
                        .filter(|v| *v != base[i] && camera.is_none_or(|_| *v != rect[i]))
                    {
                        if camera.is_none() {
                            rect[i] = legacy;
                        }
                    }
                }
                let base_port = [view.port_x, view.port_y, view.port_width, view.port_height];
                let port = ["view_xport", "view_yport", "view_wport", "view_hport"]
                    .map(|name| self.view_value(name, index).map(|v| v.real()));
                let port = std::array::from_fn(|i| port[i].unwrap_or(f64::from(base_port[i])));
                let angle = camera
                    .map(|camera| camera.angle)
                    .filter(|n| n.is_finite())
                    .unwrap_or_default();
                (rect.iter().chain(&port).all(|n| n.is_finite())
                    && rect[2] > 0.0
                    && rect[3] > 0.0
                    && port[2] > 0.0
                    && port[3] > 0.0)
                    .then_some(ActiveView {
                        index,
                        rect,
                        port,
                        angle,
                    })
            })
            .collect()
    }

    fn follow_camera_targets(&mut self) {
        let Some(room) = self.room_asset() else {
            return;
        };
        if !self.view_enabled(room) {
            return;
        }
        let limits = [f64::from(room.width), f64::from(room.height)];
        let mut updated = Vec::new();
        let ids: BTreeSet<i32> = (0..8).map(|index| self.view_camera(index)).collect();
        for id in ids {
            let Some(camera) = self.render.cameras.get(&id) else {
                continue;
            };
            if camera.target < 0 {
                continue;
            }
            let Some(target) = self
                .first(camera.target)
                .and_then(|id| self.instances.get(&id))
            else {
                continue;
            };
            let at = [target.x, target.y];
            let sizes = [camera.width, camera.height];
            let mut view = [camera.x, camera.y];
            if at
                .iter()
                .chain(&sizes)
                .chain(&view)
                .chain(&camera.border)
                .chain(&camera.speed)
                .any(|n| !n.is_finite())
            {
                continue;
            }
            for i in 0..2 {
                let size = sizes[i].max(0.0);
                let border = camera.border[i].clamp(0.0, size * 0.5);
                let lo = at[i] - size + border;
                let hi = (at[i] - border).max(lo);
                let goal = view[i]
                    .clamp(lo, hi)
                    .clamp(0.0, (limits[i] - size).max(0.0));
                let speed = camera.speed[i];
                view[i] += if speed >= 0.0 {
                    (goal - view[i]).clamp(-speed, speed)
                } else {
                    goal - view[i]
                };
            }
            if let Some(camera) = self.render.cameras.get_mut(&id) {
                if [camera.x, camera.y] != view {
                    [camera.x, camera.y] = view;
                    updated.push(id);
                }
            }
        }
        for id in updated {
            self.sync_camera_to_views(id);
        }
    }

    pub(crate) fn view_surface_id(&self, index: usize) -> i32 {
        if let Some(Value::Array(arr)) = self.variables.get("view_surface_id") {
            if let Some(val) = arr.borrow().get(index) {
                return val.id();
            }
        }
        self.render.view_surfaces.get(index).copied().unwrap_or(-1)
    }

    pub(crate) fn set_view_surface_id(&mut self, index: usize, surface_id: i32) {
        if let Some(slot) = self.render.view_surfaces.get_mut(index) {
            *slot = surface_id;
        }
        if let Some(Value::Array(arr)) = self.variables.get("view_surface_id") {
            let mut items = arr.borrow_mut();
            if index >= items.len() {
                items.resize(index + 1, Value::Int(-1));
            }
            items[index] = Value::Int(surface_id);
        } else {
            let mut items = vec![Value::Int(-1); 8.max(index + 1)];
            items[index] = Value::Int(surface_id);
            self.variables
                .insert(Arc::from("view_surface_id"), Value::array(items));
        }
    }

    fn begin_view(&mut self, view: &ActiveView, port_extent: (u32, u32), full_target: bool) {
        self.variables
            .insert(Arc::from("view_current"), Value::Int(view.index as i32));
        let Some(room) = self.room_asset() else {
            return;
        };
        let color = self
            .variables
            .get("background_color")
            .map(|color| Color(color.id() as u32))
            .unwrap_or(room.color);
        let clear = self
            .variables
            .get("background_showcolor")
            .map(Value::truth)
            .unwrap_or(room.clear);
        let cam_id = self.view_camera(view.index);
        let cam_mats = self
            .render
            .cameras
            .get(&cam_id)
            .map(|c| (c.view_matrix, c.projection_matrix))
            .unwrap_or((None, None));
        let render_mats = self.render.matrices;
        let d3d_enabled = self.render.d3d_enabled;
        if let Some(canvas) = self.canvas_target() {
            let (w, h) = canvas.dimensions();
            let port = if full_target {
                [0.0, 0.0, f64::from(w), f64::from(h)]
            } else {
                let x = f64::from(w) / f64::from(port_extent.0);
                let y = f64::from(h) / f64::from(port_extent.1);
                [
                    view.port[0] * x,
                    view.port[1] * y,
                    view.port[2] * x,
                    view.port[3] * y,
                ]
            };
            canvas.set_projection(Projection::view(view.rect, port, view.angle), port);
            let has_custom_mat = cam_mats.0.is_some()
                || cam_mats.1.is_some()
                || d3d_enabled
                || render_mats[0] != crate::render_state::IDENTITY_MATRIX
                || render_mats[1] != crate::render_state::IDENTITY_MATRIX
                || render_mats[2] != crate::render_state::IDENTITY_MATRIX;
            if has_custom_mat {
                let world_m = render_mats[2];
                let view_m = cam_mats.0.unwrap_or(render_mats[0]);
                let proj_m = cam_mats.1.unwrap_or_else(|| {
                    if render_mats[1] != crate::render_state::IDENTITY_MATRIX {
                        render_mats[1]
                    } else {
                        let [rx, ry, rw, rh] = view.rect;
                        let rw = if rw.abs() < 1e-6 { 1.0 } else { rw };
                        let rh = if rh.abs() < 1e-6 { 1.0 } else { rh };
                        [
                            2.0 / rw, 0.0, 0.0, 0.0,
                            0.0, -2.0 / rh, 0.0, 0.0,
                            0.0, 0.0, 1.0 / 32000.0, 0.0,
                            -1.0 - 2.0 * rx / rw, 1.0 + 2.0 * ry / rh, 0.5, 1.0,
                        ]
                    }
                });
                canvas.set_matrices_3d(world_m, view_m, proj_m, port);
            } else {
                canvas.clear_matrices_3d();
            }
            if clear {
                canvas.clear_view(color);
            }
        }
        if clear && self.render.gpu_recording {
            let (target_id, target_size) = self.active_gpu_target_info();
            let c = color.rgba(1.0);
            self.render.gpu_frame.push_clear(
                target_id,
                target_size,
                [
                    f32::from(c[0]) / 255.0,
                    f32::from(c[1]) / 255.0,
                    f32::from(c[2]) / 255.0,
                    1.0,
                ],
                true,
            );
        }
    }
}

fn make_audio_bus_struct(id: i32) -> Value {
    let mut fields = crate::value::FxHashMap::default();
    fields.insert(Arc::from("bypass"), Value::Bool(false));
    fields.insert(Arc::from("gain"), Value::Real(1.0));
    fields.insert(Arc::from("effects"), Value::array(vec![Value::Undefined; 8]));
    fields.insert(Arc::from("__bus_id"), Value::Int(id));
    Value::object(fields)
}

pub(crate) fn make_audio_effect_struct(kind: i32, params: Option<&Value>) -> Value {
    let mut fields = crate::value::FxHashMap::default();
    fields.insert(Arc::from("type"), Value::Int(kind));
    fields.insert(Arc::from("bypass"), Value::Bool(false));
    match kind {
        0 => {
            // Bitcrusher
            fields.insert(Arc::from("gain"), Value::Real(1.0));
            fields.insert(Arc::from("factor"), Value::Real(20.0));
            fields.insert(Arc::from("resolution"), Value::Real(8.0));
            fields.insert(Arc::from("mix"), Value::Real(0.8));
        }
        1 => {
            // Delay
            fields.insert(Arc::from("time"), Value::Real(0.2));
            fields.insert(Arc::from("feedback"), Value::Real(0.5));
            fields.insert(Arc::from("mix"), Value::Real(0.35));
        }
        2 => {
            // Gain
            fields.insert(Arc::from("gain"), Value::Real(0.5));
        }
        3 | 4 => {
            // HPF2 / LPF2
            fields.insert(Arc::from("cutoff"), Value::Real(1500.0));
            fields.insert(Arc::from("q"), Value::Real(1.5));
        }
        5 => {
            // Reverb1
            fields.insert(Arc::from("size"), Value::Real(0.6));
            fields.insert(Arc::from("damp"), Value::Real(0.1));
            fields.insert(Arc::from("mix"), Value::Real(0.35));
        }
        6 => {
            // Tremolo
            fields.insert(Arc::from("rate"), Value::Real(5.0));
            fields.insert(Arc::from("intensity"), Value::Real(1.0));
            fields.insert(Arc::from("offset"), Value::Real(0.0));
            fields.insert(Arc::from("shape"), Value::Int(0));
        }
        7..=9 => {
            // PeakEQ / HiShelf / LoShelf
            fields.insert(Arc::from("freq"), Value::Real(1500.0));
            fields.insert(Arc::from("q"), Value::Real(1.0));
            fields.insert(Arc::from("gain"), Value::Real(1.0));
        }
        _ => {}
    }
    if let Some(Value::Struct(p)) = params {
        for (k, v) in p.borrow().iter() {
            if k.as_ref() != "type" {
                fields.insert(k.clone(), v.clone());
            }
        }
    }
    Value::object(fields)
}

fn parse_audio_effect_struct(val: &Value) -> Option<crate::audio::AudioEffectParams> {
    let Value::Struct(s) = val else {
        return None;
    };
    let b = s.borrow();
    if b.get("bypass").is_some_and(Value::truth) {
        return None;
    }
    let f = |key: &str, default: f32| -> f32 {
        b.get(key)
            .map(|v| v.real() as f32)
            .filter(|n| n.is_finite())
            .unwrap_or(default)
    };
    let kind = b.get("type").map(Value::id).unwrap_or(-1);
    Some(match kind {
        0 => crate::audio::AudioEffectParams::Bitcrusher {
            gain: f("gain", 1.0),
            factor: f("factor", 20.0),
            resolution: f("resolution", 8.0),
            mix: f("mix", 0.8),
        },
        1 => crate::audio::AudioEffectParams::Delay {
            time: f("time", 0.2),
            feedback: f("feedback", 0.5),
            mix: f("mix", 0.35),
        },
        2 => crate::audio::AudioEffectParams::Gain {
            gain: f("gain", 0.5),
        },
        3 => crate::audio::AudioEffectParams::Hpf2 {
            cutoff: f("cutoff", 1500.0),
            q: f("q", 1.5),
        },
        4 => crate::audio::AudioEffectParams::Lpf2 {
            cutoff: f("cutoff", 1500.0),
            q: f("q", 1.5),
        },
        5 => crate::audio::AudioEffectParams::Reverb1 {
            size: f("size", 0.6),
            damp: f("damp", 0.1),
            mix: f("mix", 0.35),
        },
        6 => crate::audio::AudioEffectParams::Tremolo {
            rate: f("rate", 5.0),
            intensity: f("intensity", 1.0),
            offset: f("offset", 0.0),
            shape: b.get("shape").map(Value::id).unwrap_or(0),
        },
        7 => crate::audio::AudioEffectParams::PeakEq {
            freq: f("freq", 1500.0),
            q: f("q", 1.0),
            gain: f("gain", 1.0),
        },
        8 => crate::audio::AudioEffectParams::HiShelf {
            freq: f("freq", 1500.0),
            q: f("q", 1.0),
            gain: f("gain", 1.0),
        },
        9 => crate::audio::AudioEffectParams::LoShelf {
            freq: f("freq", 1500.0),
            q: f("q", 1.0),
            gain: f("gain", 1.0),
        },
        _ => return None,
    })
}

fn lerp_bgr_u32(c1: u32, c2: u32, t: f64) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let a = f64::from((c1 >> shift) & 255);
        let b = f64::from((c2 >> shift) & 255);
        ((a + (b - a) * t).round().clamp(0.0, 255.0) as u32) << shift
    };
    mix(0) | mix(8) | mix(16)
}

#[derive(Clone, Copy)]
enum ColliderKind<'a> {
    Aabb,
    Obb {
        corners: [[f64; 2]; 4],
        pos: [f64; 2],
        origin: [f64; 2],
        inv_xscale: f64,
        inv_yscale: f64,
        sin: f64,
        cos: f64,
        local_bounds: [f64; 4],
        rect_mask: bool,
    },
    Precise {
        mask: &'a [u8],
        stride: usize,
        width: i32,
        height: i32,
        pos: [f64; 2],
        origin: [f64; 2],
        inv_xscale: f64,
        inv_yscale: f64,
        min_abs_scale: f64,
        sin: f64,
        cos: f64,
    },
}

#[derive(Clone, Copy)]
struct Collider<'a> {
    aabb: [f64; 4],
    kind: ColliderKind<'a>,
}

impl Collider<'_> {
    #[inline]
    fn contains_point(&self, [wx, wy]: [f64; 2]) -> bool {
        if wx < self.aabb[0] || wx >= self.aabb[2] || wy < self.aabb[1] || wy >= self.aabb[3] {
            return false;
        }
        match self.kind {
            ColliderKind::Aabb => true,
            ColliderKind::Obb {
                pos,
                origin,
                inv_xscale,
                inv_yscale,
                sin,
                cos,
                local_bounds,
                ..
            } => {
                let rx = wx - pos[0];
                let ry = wy - pos[1];
                let lx = (rx * cos - ry * sin) * inv_xscale + origin[0];
                let ly = (rx * sin + ry * cos) * inv_yscale + origin[1];
                let in_x = if inv_xscale >= 0.0 {
                    lx >= local_bounds[0] && lx < local_bounds[2]
                } else {
                    lx > local_bounds[0] && lx <= local_bounds[2]
                };
                let in_y = if inv_yscale >= 0.0 {
                    ly >= local_bounds[1] && ly < local_bounds[3]
                } else {
                    ly > local_bounds[1] && ly <= local_bounds[3]
                };
                in_x && in_y
            }
            ColliderKind::Precise {
                mask,
                stride,
                width,
                height,
                pos,
                origin,
                inv_xscale,
                inv_yscale,
                sin,
                cos,
                ..
            } => {
                let rx = wx - pos[0];
                let ry = wy - pos[1];
                let (ux, uy) = if sin == 0.0 && cos == 1.0 {
                    (rx, ry)
                } else {
                    (rx * cos - ry * sin, rx * sin + ry * cos)
                };
                let fx = ux * inv_xscale + origin[0];
                let fy = uy * inv_yscale + origin[1];
                let tx = if inv_xscale >= 0.0 {
                    fx.floor() as i32
                } else {
                    fx.ceil() as i32 - 1
                };
                let ty = if inv_yscale >= 0.0 {
                    fy.floor() as i32
                } else {
                    fy.ceil() as i32 - 1
                };
                if tx < 0 || tx >= width || ty < 0 || ty >= height {
                    return false;
                }
                let idx = ty as usize * stride + (tx as usize >> 3);
                ((mask[idx] >> (7 - (tx & 7))) & 1) != 0
            }
        }
    }

    #[inline]
    fn min_precise_scale(&self) -> f64 {
        match self.kind {
            ColliderKind::Precise { min_abs_scale, .. } => min_abs_scale,
            _ => 1.0,
        }
    }

    fn intersects(&self, other: &Self) -> bool {
        if !overlaps(self.aabb, other.aabb) {
            return false;
        }
        match (self.kind, other.kind) {
            // GameMaker uses AABB-vs-AABB when BOTH sprites have Rectangle
            // masks (sep_masks == 0), but treats a rotated Rectangle mask as an
            // OBB whenever it collides with a Precise (sep_masks == 1) or
            // Rotated Rectangle (sep_masks == 2) mask (e.g. obj_queen_laser vs
            // obj_heart with spr_dodgeheartmask).
            (ColliderKind::Aabb, ColliderKind::Aabb)
            | (ColliderKind::Obb { rect_mask: true, .. }, ColliderKind::Aabb)
            | (ColliderKind::Aabb, ColliderKind::Obb { rect_mask: true, .. })
            | (
                ColliderKind::Obb { rect_mask: true, .. },
                ColliderKind::Obb { rect_mask: true, .. },
            ) => true,
            (ColliderKind::Obb { corners: a, .. }, ColliderKind::Aabb) => {
                sat_quads_overlap(a, rect_corners(other.aabb))
            }
            (ColliderKind::Aabb, ColliderKind::Obb { corners: b, .. }) => {
                sat_quads_overlap(rect_corners(self.aabb), b)
            }
            (ColliderKind::Obb { corners: a, .. }, ColliderKind::Obb { corners: b, .. }) => {
                sat_quads_overlap(a, b)
            }
            _ => {
                let min_x = self.aabb[0].max(other.aabb[0]);
                let min_y = self.aabb[1].max(other.aabb[1]);
                let max_x = self.aabb[2].min(other.aabb[2]);
                let max_y = self.aabb[3].min(other.aabb[3]);
                if min_x >= max_x || min_y >= max_y {
                    return false;
                }
                let check_both = |pt: [f64; 2]| match (self.kind, other.kind) {
                    (ColliderKind::Aabb, _) => other.contains_point(pt),
                    (_, ColliderKind::Aabb) => self.contains_point(pt),
                    _ => self.contains_point(pt) && other.contains_point(pt),
                };
                let step = self
                    .min_precise_scale()
                    .min(other.min_precise_scale())
                    .clamp(0.25, 1.0);
                sample_rect_any([min_x, min_y, max_x, max_y], step, check_both)
            }
        }
    }
}

#[inline]
fn rect_corners(r: [f64; 4]) -> [[f64; 2]; 4] {
    [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
}

fn sat_quads_overlap(a: [[f64; 2]; 4], b: [[f64; 2]; 4]) -> bool {
    let axes = [
        [-(a[1][1] - a[0][1]), a[1][0] - a[0][0]],
        [-(a[3][1] - a[0][1]), a[3][0] - a[0][0]],
        [-(b[1][1] - b[0][1]), b[1][0] - b[0][0]],
        [-(b[3][1] - b[0][1]), b[3][0] - b[0][0]],
    ];
    for [nx, ny] in axes {
        if nx == 0.0 && ny == 0.0 {
            return false;
        }
        let mut min_a = f64::INFINITY;
        let mut max_a = f64::NEG_INFINITY;
        for p in a {
            let proj = p[0] * nx + p[1] * ny;
            min_a = min_a.min(proj);
            max_a = max_a.max(proj);
        }
        let mut min_b = f64::INFINITY;
        let mut max_b = f64::NEG_INFINITY;
        for p in b {
            let proj = p[0] * nx + p[1] * ny;
            min_b = min_b.min(proj);
            max_b = max_b.max(proj);
        }
        if max_a <= min_b || max_b <= min_a {
            return false;
        }
    }
    true
}

#[inline]
fn sample_rect_any(
    [min_x, min_y, max_x, max_y]: [f64; 4],
    step: f64,
    mut pred: impl FnMut([f64; 2]) -> bool,
) -> bool {
    if min_x >= max_x || min_y >= max_y {
        return false;
    }
    if step >= 1.0 {
        let x0 = min_x.floor() as i32;
        let x1 = max_x.ceil() as i32;
        let y0 = min_y.floor() as i32;
        let y1 = max_y.ceil() as i32;
        for iy in y0..y1 {
            let y_lo = f64::from(iy).max(min_y);
            let y_hi = f64::from(iy + 1).min(max_y);
            if y_lo >= y_hi {
                continue;
            }
            let wy = 0.5 * (y_lo + y_hi);
            for ix in x0..x1 {
                let x_lo = f64::from(ix).max(min_x);
                let x_hi = f64::from(ix + 1).min(max_x);
                if x_lo >= x_hi {
                    continue;
                }
                let wx = 0.5 * (x_lo + x_hi);
                if pred([wx, wy]) {
                    return true;
                }
            }
        }
        return false;
    }
    let inv_step = 1.0 / step;
    let x0 = (min_x * inv_step).floor() as i64;
    let x1 = (max_x * inv_step).ceil() as i64;
    let y0 = (min_y * inv_step).floor() as i64;
    let y1 = (max_y * inv_step).ceil() as i64;
    for iy in y0..y1 {
        let y_lo = (iy as f64 * step).max(min_y);
        let y_hi = ((iy + 1) as f64 * step).min(max_y);
        if y_lo >= y_hi {
            continue;
        }
        let wy = 0.5 * (y_lo + y_hi);
        for ix in x0..x1 {
            let x_lo = (ix as f64 * step).max(min_x);
            let x_hi = ((ix + 1) as f64 * step).min(max_x);
            if x_lo >= x_hi {
                continue;
            }
            let wx = 0.5 * (x_lo + x_hi);
            if pred([wx, wy]) {
                return true;
            }
        }
    }
    false
}

fn point_segment_dist_sq(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq <= 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len_sq).clamp(0.0, 1.0)
    };
    let dx = p[0] - (a[0] + abx * t);
    let dy = p[1] - (a[1] + aby * t);
    dx * dx + dy * dy
}

#[derive(Clone, Copy)]
pub(crate) enum CollisionShape {
    Point([f64; 2]),
    Rect([f64; 4]),
    Circle([f64; 2], f64),
    Ellipse([f64; 4]),
    Line([f64; 2], [f64; 2]),
}

impl CollisionShape {
    #[inline]
    pub fn intersects_rect(self, b: [f64; 4]) -> bool {
        match self {
            Self::Point([px, py]) => px >= b[0] && px < b[2] && py >= b[1] && py < b[3],
            Self::Rect(a) => overlaps(a, b),
            Self::Circle([cx, cy], r) => {
                let (x0, x1) = (b[0].min(b[2]), b[0].max(b[2]));
                let (y0, y1) = (b[1].min(b[3]), b[1].max(b[3]));
                let nx = cx.clamp(x0, x1);
                let ny = cy.clamp(y0, y1);
                let dx = cx - nx;
                let dy = cy - ny;
                dx * dx + dy * dy <= r * r
            }
            Self::Ellipse([l, t, r, bot]) => {
                let rx = ((r - l) * 0.5).abs();
                let ry = ((bot - t) * 0.5).abs();
                if rx <= 0.0 || ry <= 0.0 {
                    return false;
                }
                let cx = (l + r) * 0.5;
                let cy = (t + bot) * 0.5;
                let (x0, x1) = (b[0].min(b[2]), b[0].max(b[2]));
                let (y0, y1) = (b[1].min(b[3]), b[1].max(b[3]));
                let nx = cx.clamp(x0, x1);
                let ny = cy.clamp(y0, y1);
                let dx = (nx - cx) / rx;
                let dy = (ny - cy) / ry;
                dx * dx + dy * dy <= 1.0
            }
            Self::Line(p0, p1) => line_intersects_rect(p0, p1, b),
        }
    }

    #[inline]
    fn contains_point(self, [px, py]: [f64; 2]) -> bool {
        match self {
            Self::Point([x, y]) => px == x && py == y,
            Self::Rect(r) => px >= r[0] && px < r[2] && py >= r[1] && py < r[3],
            Self::Circle([cx, cy], r) => {
                let dx = px - cx;
                let dy = py - cy;
                dx * dx + dy * dy <= r * r
            }
            Self::Ellipse([l, t, r, bot]) => {
                let rx = ((r - l) * 0.5).abs();
                let ry = ((bot - t) * 0.5).abs();
                if rx <= 0.0 || ry <= 0.0 {
                    return false;
                }
                let dx = (px - (l + r) * 0.5) / rx;
                let dy = (py - (t + bot) * 0.5) / ry;
                dx * dx + dy * dy <= 1.0
            }
            Self::Line(p0, p1) => point_segment_dist_sq([px, py], p0, p1) <= 0.25,
        }
    }

    fn intersects_collider(self, collider: &Collider<'_>, precise: bool) -> bool {
        if !self.intersects_rect(collider.aabb) {
            return false;
        }
        // GameMaker's `prec = false` only skips pixel-precise masks (`sep_masks == 1`)
        // and axis-aligned rectangle masks (`sep_masks == 0`); sprites with a
        // Rotated Rectangle collision mask (`sep_masks == 2`, `rect_mask == false`)
        // always collide using their oriented bounding box (e.g. angled `obj_doorAny`
        // in `room_dw_puzzlecloset_0`/`3` checked by `obj_mainchara` with `prec = false`).
        if matches!(collider.kind, ColliderKind::Aabb)
            || (!precise && !matches!(collider.kind, ColliderKind::Obb { rect_mask: false, .. }))
        {
            return true;
        }
        match self {
            Self::Point(p) => collider.contains_point(p),
            Self::Rect(r) => match collider.kind {
                ColliderKind::Obb { corners, .. } => sat_quads_overlap(rect_corners(r), corners),
                _ => Collider {
                    aabb: r,
                    kind: ColliderKind::Aabb,
                }
                .intersects(collider),
            },
            Self::Line(p0, p1) => match collider.kind {
                ColliderKind::Aabb => true,
                ColliderKind::Obb {
                    pos,
                    origin,
                    inv_xscale,
                    inv_yscale,
                    sin,
                    cos,
                    local_bounds,
                    ..
                } => {
                    let to_local = |[wx, wy]: [f64; 2]| {
                        let rx = wx - pos[0];
                        let ry = wy - pos[1];
                        [
                            (rx * cos - ry * sin) * inv_xscale + origin[0],
                            (rx * sin + ry * cos) * inv_yscale + origin[1],
                        ]
                    };
                    line_intersects_rect(to_local(p0), to_local(p1), local_bounds)
                }
                ColliderKind::Precise { min_abs_scale, .. } => {
                    let Some((t0, t1)) = line_clip_rect(p0, p1, collider.aabb) else {
                        return false;
                    };
                    let dx = p1[0] - p0[0];
                    let dy = p1[1] - p0[1];
                    let clipped_len = (t1 - t0) * dx.hypot(dy);
                    let step = (min_abs_scale * 0.5).clamp(0.125, 0.5);
                    let steps = (clipped_len / step).ceil().max(1.0) as usize;
                    for i in 0..=steps {
                        let t = t0 + (t1 - t0) * (i as f64 / steps as f64);
                        if collider.contains_point([p0[0] + dx * t, p0[1] + dy * t]) {
                            return true;
                        }
                    }
                    false
                }
            },
            Self::Circle(center, r) => {
                if let ColliderKind::Obb { corners, .. } = collider.kind {
                    if collider.contains_point(center) {
                        return true;
                    }
                    let r2 = r * r;
                    for i in 0..4 {
                        if point_segment_dist_sq(center, corners[i], corners[(i + 1) & 3]) <= r2 {
                            return true;
                        }
                    }
                    return false;
                }
                let min_x = (center[0] - r).max(collider.aabb[0]);
                let min_y = (center[1] - r).max(collider.aabb[1]);
                let max_x = (center[0] + r).min(collider.aabb[2]);
                let max_y = (center[1] + r).min(collider.aabb[3]);
                if collider.contains_point(center) {
                    return true;
                }
                let step = collider.min_precise_scale().clamp(0.25, 1.0);
                sample_rect_any([min_x, min_y, max_x, max_y], step, |pt| {
                    self.contains_point(pt) && collider.contains_point(pt)
                })
            }
            Self::Ellipse(rect) => {
                let min_x = rect[0].max(collider.aabb[0]);
                let min_y = rect[1].max(collider.aabb[1]);
                let max_x = rect[2].min(collider.aabb[2]);
                let max_y = rect[3].min(collider.aabb[3]);
                let center = [(rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5];
                if collider.contains_point(center) {
                    return true;
                }
                let step = collider.min_precise_scale().clamp(0.25, 1.0);
                sample_rect_any([min_x, min_y, max_x, max_y], step, |pt| {
                    self.contains_point(pt) && collider.contains_point(pt)
                })
            }
        }
    }
}

fn line_clip_rect(p0: [f64; 2], p1: [f64; 2], r: [f64; 4]) -> Option<(f64, f64)> {
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    let d = [p1[0] - p0[0], p1[1] - p0[1]];
    for axis in 0..2 {
        let min = r[axis];
        let max = r[axis + 2];
        if d[axis].abs() < 1e-12 {
            if p0[axis] < min || p0[axis] > max {
                return None;
            }
        } else {
            let inv = 1.0 / d[axis];
            let mut near = (min - p0[axis]) * inv;
            let mut far = (max - p0[axis]) * inv;
            if near > far {
                std::mem::swap(&mut near, &mut far);
            }
            t0 = t0.max(near);
            t1 = t1.min(far);
            if t0 > t1 {
                return None;
            }
        }
    }
    Some((t0, t1))
}

fn line_intersects_rect(p0: [f64; 2], p1: [f64; 2], r: [f64; 4]) -> bool {
    line_clip_rect(p0, p1, r).is_some()
}

/// Sub-pixel tolerance for AABB overlap tests. GameMaker's room editor often
/// serializes integer tile scales with tiny `f32` drift (e.g. `1.00000155` or
/// `3.00000143` on 40x40 `obj_climb_climbable` instances in DELTARUNE Ch4),
/// which would otherwise extend `bbox_bottom` by ~0.00006–0.00016 px and cause
/// `place_meeting` to falsely collide one full tile outside the wall.
const COLLISION_EPSILON: f64 = 1e-3;

#[inline(always)]
pub(crate) fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] + COLLISION_EPSILON < b[2]
        && a[2] > b[0] + COLLISION_EPSILON
        && a[1] + COLLISION_EPSILON < b[3]
        && a[3] > b[1] + COLLISION_EPSILON
}


fn shared_save_namespace(name: &str, display_name: &str) -> String {
    let lower_name = name.to_ascii_lowercase();
    let lower_disp = display_name.to_ascii_lowercase();
    if lower_name.contains("deltarune")
        || lower_disp.contains("deltarune")
        || lower_name.contains("survey_program")
        || lower_disp.contains("survey_program")
    {
        return "DELTARUNE".to_string();
    }
    let raw = if !name.trim().is_empty() {
        name.trim()
    } else {
        display_name.trim()
    };
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if clean.is_empty() {
        "gmvm_saves".to_string()
    } else {
        clean
    }
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = crate::vfs::canonicalize(path) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(canon) = crate::vfs::canonicalize(cur) {
            let mut full = canon;
            for part in tail.into_iter().rev() {
                full.push(part);
            }
            return full;
        }
        let Some(name) = cur.file_name() else {
            return path.to_path_buf();
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return path.to_path_buf();
        };
        cur = parent;
    }
}

fn default_save_root(namespace: &str, fallback: &Path) -> PathBuf {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = fallback;
        PathBuf::from(format!("__gmvm_saves/{namespace}"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(custom) = std::env::var_os("GMVM_SAVE_DIR").filter(|v| !v.is_empty()) {
            return canonicalize_best_effort(&PathBuf::from(custom));
        }
        let base: Option<PathBuf> = {
            #[cfg(target_os = "windows")]
            {
                std::env::var_os("LOCALAPPDATA")
                    .or_else(|| std::env::var_os("APPDATA"))
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            }
            #[cfg(target_os = "macos")]
            {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
            }
            #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
            {
                std::env::var_os("XDG_DATA_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME")
                            .filter(|v| !v.is_empty())
                            .map(|h| PathBuf::from(h).join(".local").join("share"))
                    })
            }
        };
        match base {
            Some(dir) => canonicalize_best_effort(&dir.join(namespace)),
            None => canonicalize_best_effort(fallback),
        }
    }
}

impl Vm {
    pub fn read_game(bytes: &[u8]) -> Result<Self> {
        let archive = Archive::parse(bytes)?;
        let program = Program::parse(&archive)?;
        let assets = GameAssets::parse(&archive, &program)?;
        let mut vm = Self::new(program);
        vm.world.assets = assets;
        vm.world.ensure_count_tables();
        if let Ok(id) = i32::try_from(vm.program.info.last_instance) {
            vm.world.next_id = INSTANCE_BASE.max(id.saturating_add(1));
        }
        vm.set_game_directory(PathBuf::from("."));
        vm.world.audio = crate::audio::Audio::parse(&archive, &vm.program.info)?;
        if vm.program.info.version[0] < 2 {
            vm.world.render.forced_depth = Some(0);
        }
        Ok(vm)
    }

    pub fn save_namespace(&self) -> String {
        shared_save_namespace(&self.program.info.name, &self.program.info.display_name)
    }

    fn refresh_default_save_root(&mut self) {
        if self.world.save_root_explicit {
            return;
        }
        let ns = self.save_namespace();
        self.world.save_root = default_save_root(&ns, &self.world.root);
    }

    pub fn set_save_directory(&mut self, path: PathBuf) {
        self.world.save_root = canonicalize_best_effort(&path);
        self.world.save_root_explicit = true;
    }

    pub fn save_directory(&self) -> &Path {
        &self.world.save_root
    }

    pub fn set_game_directory(&mut self, path: PathBuf) {
        self.world.root = crate::vfs::canonicalize(&path).unwrap_or(path);
        self.world.bundle_root = self.world.root.clone();
        self.refresh_default_save_root();
    }

    pub fn set_target_os(&mut self, os: i32) {
        self.world.target_os = os;
    }

    pub fn set_vfs_roots(&mut self, root: PathBuf, bundle_root: PathBuf) {
        self.world.root = root;
        self.world.bundle_root = bundle_root;
        self.refresh_default_save_root();
    }

    pub(crate) fn request_game_change(&mut self, directory: &str, arguments: &str) -> Result<()> {
        let directory = directory.replace('\\', "/");
        let trimmed_dir = directory.trim_start_matches('/');
        let resolve_dir = |rel: &str| -> Option<PathBuf> {
            resolve_path_ci(&self.world.root, rel)
                .or_else(|| resolve_path_ci(&self.world.bundle_root, rel))
        };
        let root = if trimmed_dir.is_empty() || trimmed_dir == "." {
            self.world.root.clone()
        } else {
            resolve_dir(trimmed_dir)
                .or_else(|| {
                    if trimmed_dir.contains("_windows") {
                        resolve_dir(&trimmed_dir.replace("_windows", "_mac"))
                    } else if trimmed_dir.contains("_mac") {
                        resolve_dir(&trimmed_dir.replace("_mac", "_windows"))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| self.world.root.join(trimmed_dir))
        };
        let root = crate::vfs::canonicalize(&root)
            .map_err(|err| Error::new(format!("game_change directory {directory:?}: {err}")))?;
        if !root.starts_with(&self.world.bundle_root) {
            return Err(Error::new("game_change directory outside the game bundle"));
        }
        let mut parameters = launch_words(arguments)?;
        let game_file = if let Some(index) = parameters.iter().position(|arg| arg == "-game") {
            if index + 1 == parameters.len() {
                return Err(Error::new("game_change -game requires a filename"));
            }
            let raw = parameters[index + 1].replace('\\', "/");
            parameters.drain(index..index + 2);
            raw
        } else {
            String::new()
        };
        let trimmed_file = game_file.trim_start_matches('/');
        let mut candidates: Vec<&str> = Vec::new();
        if !trimmed_file.is_empty() {
            candidates.push(trimmed_file);
        }
        for fallback in ["game.ios", "data.ios", "data.win", "game.unx", "game.droid"] {
            if !candidates.contains(&fallback) {
                candidates.push(fallback);
            }
        }
        let archive_candidate = candidates
            .iter()
            .find_map(|name| {
                resolve_path_ci(&root, name)
                    .or_else(|| resolve_path_ci(&self.world.root, name))
                    .or_else(|| resolve_path_ci(&self.world.bundle_root, name))
                    .filter(|p| crate::vfs::is_file(p))
            })
            .unwrap_or_else(|| {
                root.join(if trimmed_file.is_empty() {
                    "data.win"
                } else {
                    trimmed_file
                })
            });
        let archive = crate::vfs::canonicalize(&archive_candidate)
            .map_err(|err| Error::new(format!("game_change archive {game_file:?}: {err}")))?;
        if !archive.starts_with(&self.world.bundle_root) || !crate::vfs::is_file(&archive) {
            return Err(Error::new("game_change archive outside the game bundle"));
        }
        self.world.pending_game = Some(GameChange {
            archive,
            parameters,
        });
        self.world.ended = true;
        Ok(())
    }

    fn change_game_if_requested(&mut self) -> Result<()> {
        let Some(request) = self.world.pending_game.take() else {
            return Ok(());
        };
        let bytes = crate::vfs::read(&request.archive)?;
        let mut next = Self::read_game(&bytes)?;
        self.world.ended = false;
        self.broadcast(7, 3, false)?;
        if let Some(ini) = self.ini.take() {
            ini.close()?;
        }
        next.world.root = request
            .archive
            .parent()
            .unwrap_or(&self.world.root)
            .to_path_buf();
        next.world.bundle_root = self.world.bundle_root.clone();
        next.world.save_root = self.world.save_root.clone();
        next.world.save_root_explicit = self.world.save_root_explicit;
        next.world.target_os = self.world.target_os;
        next.world.launch_args = request.parameters;
        next.world.render.fullscreen = self.world.render.fullscreen;
        next.world.render.display_size = self.world.render.display_size;
        next.world.render.window_size = self.world.render.window_size;
        next.world.render.gpu_recording = self.world.render.gpu_recording;
        next.world.game_generation = self.world.game_generation.saturating_add(1);
        #[cfg(feature = "gpu")]
        {
            if let Some(mut exec) = self.world.gpu_shader_exec.take() {
                exec.reset_asset_caches();
                next.world.gpu_shader_exec = Some(exec);
            }
            next.world.gpu_shader_init_attempted = self.world.gpu_shader_init_attempted;
            next.world.force_gpu_shaders = self.world.force_gpu_shaders;
        }
        next.world.delta_time_us = self.world.delta_time_us;
        next.instruction_limit = self.instruction_limit;
        next.total_instructions = self.total_instructions;
        next.debug_log = std::mem::take(&mut self.debug_log);
        next.trace = self.trace;
        next.start_game()?;
        self.world.audio.handoff_device(&mut next.world.audio);
        *self = next;
        Ok(())
    }

    fn restart_game_if_requested(&mut self) -> Result<()> {
        if !self.world.restart_requested {
            return Ok(());
        }
        self.world.restart_requested = false;
        self.broadcast(7, 3, false)?;
        self.world.audio.clear();
        self.world.activate_all();
        for id in self.world.order.clone() {
            self.destroy_instance(id, false, 0)?;
        }
        self.world.remove_destroyed();
        self.world.room = -1;
        self.world.next_room = None;
        self.world.render.application_size = None;
        self.world.ticks = 0;
        self.time_sources.clear();
        let first = self.program.info.room_order.first().copied().unwrap_or(0);
        self.change_room(first)
    }

    pub fn start_game(&mut self) -> Result<()> {
        self.world.ensure_count_tables();
        let order = self.program.info.room_order.clone();
        let room = order.first().copied().unwrap_or(0);
        self.world
            .variables
            .insert(Arc::from("room_first"), Value::Int(room));
        if let Some(&last) = order.last() {
            self.world
                .variables
                .insert(Arc::from("room_last"), Value::Int(last));
        }
        self.run_initializers()?;
        self.change_room(room)
    }

    pub fn set_gpu_recording(&mut self, enabled: bool) {
        self.world.render.gpu_recording = enabled;
    }

    #[cfg(feature = "gpu")]
    pub fn attach_gpu_executor(&mut self, exec: crate::gpu::GpuShaderExecutor) {
        self.world.gpu_shader_exec = Some(exec);
        self.world.gpu_shader_init_attempted = true;
    }

    #[cfg(feature = "gpu")]
    pub fn set_force_gpu_shaders(&mut self, enabled: bool) {
        self.world.force_gpu_shaders = enabled;
    }

    pub fn game_generation(&self) -> u64 {
        self.world.game_generation
    }

    pub fn gpu_frame(&self) -> &crate::gpu_cmd::GpuFrame {
        &self.world.render.gpu_frame
    }

    pub fn prewarm_textures(&self) {
        self.world.assets.graphics.prewarm_textures();
    }

    pub fn graphics(&self) -> &crate::graphics::Graphics {
        &self.world.assets.graphics
    }

    pub fn shader_sources(&self) -> &[crate::shader_transpiler::RawShaderSource] {
        &self.world.assets.shader_sources
    }

    pub fn room_count(&self) -> usize {
        self.world.assets.rooms.len()
    }

    pub fn room_name(&self) -> &str {
        self.world
            .room_asset()
            .map(|r| r.name.as_ref())
            .unwrap_or("")
    }

    pub fn goto_room_index(&mut self, id: i32) -> Result<()> {
        self.world.next_room = Some(id);
        self.world.target_room = id;
        Ok(())
    }

    pub fn frame(&self) -> Option<&Canvas> {
        self.world.presented.as_ref().or(self.world.canvas.as_ref())
    }

    pub fn audio_samples(&self) -> &[f32] {
        self.world.audio.mixed()
    }

    pub fn audio_output(&self) -> crate::AudioOutput {
        self.world.audio.output()
    }

    pub fn use_audio_device_clock(&mut self) {
        self.world.audio.use_device_clock();
    }

    pub fn frame_rate(&self) -> f64 {
        self.world.fps
    }

    pub fn set_delta_time_us(&mut self, microseconds: f64) {
        if microseconds.is_finite() && microseconds >= 0.0 {
            self.world.delta_time_us = Some(microseconds);
        }
    }

    pub fn reset_delta_time(&mut self) {
        self.world.delta_time_us = None;
    }

    pub fn game_location(&self) -> String {
        match self.world.room_asset() {
            Some(room) => format!("{} / {}", self.program.info.display_name, room.name),
            None => self.program.info.display_name.to_string(),
        }
    }

    /// Debug helper: formats the given variables of every instance of `object` (by name or "global").
    pub fn debug_watch(&self, object: &str, vars: &[String]) -> String {
        if object == "global" {
            return vars
                .iter()
                .map(|v| format!("{v}={}", self.globals.get(v.as_str()).cloned().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join(" ");
        }
        let Some(&obj) = self.world.assets.names.get(object) else {
            return format!("{object}: unknown");
        };
        let mut out = Vec::new();
        for id in self.world.select(obj) {
            let fields: Vec<String> = vars
                .iter()
                .map(|v| {
                    let val = self.world.get_instance_var(id, v).unwrap_or_default();
                    format!("{v}={val}")
                })
                .collect();
            out.push(format!("{id}[{}]", fields.join(" ")));
        }
        out.join(" | ")
    }

    pub fn debug_instance_var(&self, object: &str, var: &str) -> Vec<(i32, Value)> {
        let Some(&obj) = self.world.assets.names.get(object) else {
            return Vec::new();
        };
        self.world
            .select(obj)
            .into_iter()
            .map(|id| (id, self.world.get_instance_var(id, var).unwrap_or_default()))
            .collect()
    }

    pub fn debug_instance_vars(&self, object: &str) -> Vec<(i32, Vec<(String, Value)>)> {
        let Some(&obj) = self.world.assets.names.get(object) else {
            return Vec::new();
        };
        self.world
            .select(obj)
            .into_iter()
            .filter_map(|id| {
                let inst = self.world.instances.get(&id)?;
                let mut pairs: Vec<(String, Value)> = inst
                    .vars
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect();
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                Some((id, pairs))
            })
            .collect()
    }

    pub fn ended(&self) -> bool {
        self.world.ended && self.world.pending_game.is_none()
    }

    pub fn set_launch_args(&mut self, args: Vec<String>) {
        self.world.launch_args = args;
    }

    pub fn enable_gamepads(&mut self) {
        self.world.pads.available = true;
    }

    pub fn update_gamepad(&mut self, slot: i32, name: &str, buttons: [f64; 16], axes: [f64; 4]) {
        self.world.pads.update(slot, name, buttons, axes);
    }

    pub fn remove_gamepad(&mut self, slot: i32) {
        self.world.pads.remove(slot);
    }

    pub fn take_gamepad_feedback(&mut self, slot: i32) -> (Option<(f64, f64)>, Option<[u8; 3]>) {
        self.world.pads.take_feedback(slot)
    }

    pub fn gamepad_vibration(&self, slot: i32) -> (f64, f64) {
        self.world.pads.vibration(slot)
    }

    pub fn stop_gamepad_vibration(&mut self) {
        self.world.pads.stop_all_vibration();
    }

    pub fn key(&mut self, key: i32, down: bool) {
        self.world.input.key(key, down);
    }

    pub fn clear_input(&mut self) {
        self.world.input.clear_all();
    }

    /// Extract a window/tab icon from a sibling `.exe` (PE `RT_GROUP_ICON`) if present,
    /// otherwise fall back to the best icon/logo sprite embedded in `data.win`.
    pub fn game_icon(&self) -> Option<Canvas> {
        let mut search_dirs = Vec::new();
        search_dirs.push(self.world.root.clone());
        if let Some(parent) = self.world.root.parent() {
            if !search_dirs.iter().any(|p| p == parent) {
                search_dirs.push(parent.to_path_buf());
            }
        }
        if !self.world.bundle_root.as_os_str().is_empty()
            && !search_dirs.iter().any(|p| p == &self.world.bundle_root)
        {
            search_dirs.push(self.world.bundle_root.clone());
        }
        let game_name = self.program.info.name.to_ascii_lowercase();
        let display_name = self.program.info.display_name.to_ascii_lowercase();
        for dir in search_dirs {
            let Ok(mut names) = crate::vfs::read_dir_names(&dir) else {
                continue;
            };
            names.retain(|n| n.to_ascii_lowercase().ends_with(".exe"));
            names.sort_by_key(|n| {
                let stem = n
                    .strip_suffix(".exe")
                    .or_else(|| n.strip_suffix(".EXE"))
                    .unwrap_or(n)
                    .to_ascii_lowercase();
                let exact = stem == game_name || stem == display_name;
                (!exact, n.clone())
            });
            for name in names {
                let path = if dir.as_os_str().is_empty() {
                    PathBuf::from(&name)
                } else {
                    dir.join(&name)
                };
                if let Ok(bytes) = crate::vfs::read(&path) {
                    if let Some(icon) = crate::graphics::decode_pe_icon(&bytes) {
                        return Some(icon);
                    }
                }
            }
        }
        self.world.assets.graphics.extract_sprite_icon()
    }

    pub fn mouse_move(&mut self, x: f64, y: f64) {
        self.world.input.mouse_pos = [x, y];
    }

    pub fn mouse_button(&mut self, button: i32, down: bool) {
        self.world.input.mouse_button(button, down);
    }

    pub fn mouse_wheel(&mut self, delta: i32) {
        self.world.input.mouse_wheel += delta;
    }

    pub fn set_display_size(&mut self, width: u32, height: u32) {
        self.world.render.display_size = Some((width.max(1), height.max(1)));
    }

    pub fn display_size(&self) -> (u32, u32) {
        self.world
            .render
            .display_size
            .unwrap_or_else(|| self.window_size())
    }

    pub fn has_explicit_window_size(&self) -> bool {
        self.world.render.window_size.is_some()
    }

    pub fn window_size(&self) -> (u32, u32) {
        if let Some(size) = self.world.render.window_size {
            return size;
        }
        if let Some(size) = self.world.render.application_size {
            return size;
        }
        if let Some(room) = self.world.room_asset() {
            if self.world.view_enabled(room) {
                if let Some(size) = port_extent(&self.world.visible_viewports()) {
                    return size;
                }
            }
        }
        let info = &self.program.info;
        (info.width.max(1), info.height.max(1))
    }

    pub fn window_caption(&self) -> &str {
        self.world
            .render
            .window_caption
            .as_deref()
            .unwrap_or(&self.program.info.display_name)
    }

    pub fn fullscreen(&self) -> bool {
        self.world.render.fullscreen
    }

    pub fn borderless_fullscreen(&self) -> bool {
        self.world.render.borderless_fullscreen
    }

    fn change_room(&mut self, room: i32) -> Result<()> {
        self.reset_budget();
        let definition = self
            .world
            .assets
            .rooms
            .get(room as usize)
            .cloned()
            .ok_or_else(|| Error::new(format!("unknown room {room}")))?;
        self.world.next_room = None;
        let first_room = self.world.room < 0;
        let prev_room = self.world.room;
        if !first_room {
            self.broadcast(7, 5, false)?;
            self.world.remove_destroyed();
            let prev_persistent = prev_room != room
                && self
                    .world
                    .assets
                    .rooms
                    .get(prev_room as usize)
                    .is_some_and(|r| r.persistent);
            if prev_persistent {
                let mut saved_instances = Vec::new();
                for id in self.world.order.clone() {
                    if self
                        .world
                        .instances
                        .get(&id)
                        .is_some_and(|instance| !instance.persistent)
                    {
                        let was_deactivated = self.world.deactivated.remove(&id);
                        if let Some(inst) = self.world.instances.remove(&id) {
                            self.world.remove_object_instance(inst.object, id);
                            if !was_deactivated {
                                self.world.sub_active_counts(inst.object);
                            }
                            saved_instances.push((id, inst, was_deactivated));
                        }
                    }
                }
                self.world
                    .order
                    .retain(|id| self.world.instances.contains_key(id));
                let mut view_cameras = Vec::new();
                if let Some(Value::Array(arr)) = self.world.variables.get("view_camera") {
                    for (idx, val) in arr.borrow().iter().enumerate() {
                        let cam_id = val.id();
                        if let Some(cam) = self.world.render.cameras.get(&cam_id) {
                            view_cameras.push((idx, cam.clone()));
                        }
                    }
                }
                let mut view_vars = Vec::new();
                for name in [
                    "view_enabled",
                    "view_visible",
                    "view_xview",
                    "view_yview",
                    "view_wview",
                    "view_hview",
                    "view_xport",
                    "view_yport",
                    "view_wport",
                    "view_hport",
                    "view_surface_id",
                ] {
                    if let Some(val) = self.world.variables.get(name) {
                        view_vars.push((name, val.clone()));
                    }
                }
                let saved_layers = std::mem::take(&mut self.world.layers);
                self.world.persistent_rooms.insert(
                    prev_room,
                    SavedRoomState {
                        instances: saved_instances,
                        layers: saved_layers,
                        view_cameras,
                        view_vars,
                    },
                );
            } else {
                self.world.persistent_rooms.remove(&prev_room);
                for id in self.world.order.clone() {
                    if self
                        .world
                        .instances
                        .get(&id)
                        .is_some_and(|instance| !instance.persistent)
                    {
                        self.destroy_instance(id, false, 0)?;
                    }
                }
                self.world.remove_destroyed();
            }
        }
        self.world.detached_instances.clear();
        self.world
            .method_bound_instances
            .retain(|id| self.world.instances.contains_key(id));
        self.world.activate_all();
        self.world.room = room;
        self.world.variables.remove("background_color");
        self.world.variables.remove("background_showcolor");
        self.world.fps = if self.program.info.fps.is_finite()
            && (1.0..=1000.0).contains(&self.program.info.fps)
        {
            self.program.info.fps
        } else {
            f64::from(definition.speed.clamp(1, 1000))
        };
        self.world.render.view_surfaces = [-1; 8];
        self.world.render.part_systems.retain(|_, sys| sys.persistent);
        for id in self.world.render.room_cameras.drain(..) {
            self.world.render.cameras.remove(&id);
        }
        self.world.render.set_default_camera(Camera {
            width: f64::from(definition.width.max(1)),
            height: f64::from(definition.height.max(1)),
            ..Camera::default()
        });

        if let Some(saved) = self.world.persistent_rooms.remove(&room) {
            self.world.layers = saved.layers;
            let mut camera_ids = vec![Value::Int(-1); 8];
            for (idx, cam) in saved.view_cameras {
                if let Some(slot) = camera_ids.get_mut(idx) {
                    let id = self.world.render.set_room_camera(idx, cam);
                    *slot = Value::Int(id);
                }
            }
            self.world
                .variables
                .insert(Arc::from("view_camera"), Value::array(camera_ids));
            self.world
                .variables
                .insert(Arc::from("view_current"), Value::Int(0));
            for (name, val) in saved.view_vars {
                self.world.variables.insert(Arc::from(name), val);
            }
            for (id, inst, was_deactivated) in saved.instances {
                if self.world.instances.contains_key(&id) {
                    continue;
                }
                let obj = inst.object;
                self.world.destroyed_instances.remove(&id);
                self.world.instances.insert(id, inst);
                self.world.order.push(id);
                self.world.push_object_instance(obj, id);
                if was_deactivated {
                    self.world.deactivated.insert(id);
                } else {
                    self.world.add_active_counts(obj);
                }
            }
            self.broadcast(7, 4, false)?;
            return Ok(());
        }

        self.world.layers = definition.layers;
        let mut camera_ids = vec![Value::Int(-1); 8];
        for (idx, slot) in camera_ids.iter_mut().enumerate() {
            if let Some(view) = definition.views.get(idx) {
                let width = if view.width > 0 {
                    f64::from(view.width)
                } else {
                    f64::from(definition.width.max(1))
                };
                let height = if view.height > 0 {
                    f64::from(view.height)
                } else {
                    f64::from(definition.height.max(1))
                };
                let id = self.world.render.set_room_camera(
                    idx,
                    Camera {
                        x: f64::from(view.x),
                        y: f64::from(view.y),
                        width,
                        height,
                        target: view.target,
                        border: view.border.map(f64::from),
                        speed: view.speed.map(f64::from),
                        ..Camera::default()
                    },
                );
                *slot = Value::Int(id);
            } else if idx == 0 {
                let id = self.world.render.set_room_camera(
                    0,
                    Camera {
                        width: f64::from(definition.width.max(1)),
                        height: f64::from(definition.height.max(1)),
                        ..Camera::default()
                    },
                );
                *slot = Value::Int(id);
            }
        }
        self.world
            .variables
            .insert(Arc::from("view_camera"), Value::array(camera_ids));
        self.world.variables.insert(
            Arc::from("view_enabled"),
            Value::Bool(definition.views_enabled),
        );
        self.world
            .variables
            .insert(Arc::from("view_current"), Value::Int(0));
        let views: [View; 8] =
            std::array::from_fn(|i| definition.views.get(i).copied().unwrap_or_default());
        for (name, values) in [
            ("view_visible", views.map(|v| Value::Bool(v.visible))),
            ("view_xview", views.map(|v| Value::Int(v.x))),
            ("view_yview", views.map(|v| Value::Int(v.y))),
            ("view_wview", views.map(|v| Value::Int(v.width))),
            ("view_hview", views.map(|v| Value::Int(v.height))),
            ("view_xport", views.map(|v| Value::Int(v.port_x))),
            ("view_yport", views.map(|v| Value::Int(v.port_y))),
            ("view_wport", views.map(|v| Value::Int(v.port_width))),
            ("view_hport", views.map(|v| Value::Int(v.port_height))),
            ("view_surface_id", [const { Value::Int(-1) }; 8]),
        ] {
            self.world
                .variables
                .insert(Arc::from(name), Value::array(values.into()));
        }
        if self.world.render.application_size.is_none() {
            let active_views = self.world.visible_viewports();
            let fallback = if definition.width > 0 && definition.height > 0 {
                (definition.width, definition.height)
            } else {
                self.window_size()
            };
            let extent = port_extent(&active_views).unwrap_or(fallback);
            self.world.render.application_size = Some(extent);
        }
        let mut created = Vec::with_capacity(definition.placements.len());
        for placement in definition.placements {
            if self.world.instances.contains_key(&placement.id) {
                continue;
            }
            self.insert_instance(placement)?;
            created.push(placement);
        }
        for placement in created {
            self.create_events(placement, 0)?;
        }
        if first_room {
            self.broadcast(7, 2, false)?;
        }
        if let Some(code) = definition.creation {
            let dummy = Receiver::Struct(Default::default());
            let context = Context {
                this: dummy.clone(),
                other: dummy,
                event: None,
            };
            self.run_code(code, context, Vec::new(), 0)?;
        }
        self.broadcast(7, 4, false)?;
        Ok(())
    }

    fn insert_instance(&mut self, placement: Placement) -> Result<()> {
        let object = self
            .world
            .assets
            .objects
            .get(placement.obj as usize)
            .ok_or_else(|| Error::new(format!("unknown object {}", placement.obj)))?;
        if self.world.instances.len() >= MAX_INSTANCES
            || placement.id < INSTANCE_BASE
            || self.world.instances.contains_key(&placement.id)
        {
            return Err(Error::new(format!(
                "cannot allocate instance {}",
                placement.id
            )));
        }
        let [x, y] = placement.position;
        let mut inst = Instance {
            object: placement.obj,
            x,
            y,
            xstart: x,
            ystart: y,
            xprevious: x,
            yprevious: y,
            hspeed: 0.0,
            vspeed: 0.0,
            speed: 0.0,
            direction: 0.0,
            friction: 0.0,
            gravity: 0.0,
            gravity_direction: 270.0,
            sprite_index: object.sprite,
            mask_index: object.mask,
            image_index: placement.image_index,
            image_speed: placement.image_speed,
            image_xscale: placement.scale[0],
            image_yscale: placement.scale[1],
            image_angle: placement.rotation,
            image_alpha: f64::from(placement.color >> 24) / 255.0,
            image_blend: placement.color & 0x00ff_ffff,
            depth: f64::from(placement.depth.unwrap_or(object.depth)),
            depth_order: 0,
            layer: placement.layer.unwrap_or(-1),
            visible: object.visible,
            solid: object.solid,
            persistent: object.persistent,
            path_index: -1,
            path_position: 0.0,
            path_positionprevious: 0.0,
            path_speed: 0.0,
            path_scale: 1.0,
            path_orientation: 0.0,
            path_endaction: 0,
            path_origin: [0.0, 0.0],
            path_anchor: [0.0, 0.0],
            timeline_index: -1,
            timeline_position: 0.0,
            timeline_speed: 1.0,
            timeline_running: false,
            timeline_loop: false,
            alarm: [-1; 12],
            alarm_array: None,
            vars: FxHashMap::default(),
        };
        inst.depth_order = self.world.alloc_depth_order();
        self.world.destroyed_instances.remove(&placement.id);
        self.world.instances.insert(placement.id, inst);
        self.world.order.push(placement.id);
        self.world.push_object_instance(placement.obj, placement.id);
        self.world.add_active_counts(placement.obj);
        self.world.next_id = self.world.next_id.max(placement.id.saturating_add(1));
        Ok(())
    }

    pub(crate) fn spawn(
        &mut self,
        x: f64,
        y: f64,
        object: i32,
        layer: Option<(i32, i32)>,
        depth: usize,
    ) -> Result<i32> {
        self.spawn_with_vars(x, y, object, layer, None, depth)
    }

    pub(crate) fn spawn_with_vars(
        &mut self,
        x: f64,
        y: f64,
        object: i32,
        layer: Option<(i32, i32)>,
        var_struct: Option<crate::value::Struct>,
        depth: usize,
    ) -> Result<i32> {
        let id = self.world.next_id;
        let placement = Placement {
            obj: object,
            id,
            position: [x, y],
            scale: [1.0, 1.0],
            rotation: 0.0,
            color: 0xff_ff_ff_ff,
            image_index: 0.0,
            image_speed: 1.0,
            pre_create: None,
            creation: None,
            depth: layer.map(|(_, depth)| depth),
            layer: layer.map(|(id, _)| id),
        };
        self.insert_instance(placement)?;
        if let Some((layer_id, _)) = layer {
            if layer_id >= 0 {
                if let Some(target_layer) = self.world.layers.iter_mut().find(|l| l.id == layer_id)
                {
                    if let LayerData::Instances(instances) = &mut target_layer.data {
                        instances.push(id);
                    }
                }
            }
        }
        self.create_events_with_vars(placement, var_struct, depth)?;
        Ok(id)
    }

    pub(crate) fn copy_instance(
        &mut self,
        src_id: i32,
        perform_event: bool,
        depth: usize,
    ) -> Result<i32> {
        let Some(mut copied) = self.world.instances.get(&src_id).map(Instance::clone_for_copy) else {
            return Ok(-4);
        };
        if self.world.instances.len() >= MAX_INSTANCES {
            return Err(Error::new("cannot allocate copied instance"));
        }
        copied.depth_order = self.world.alloc_depth_order();
        let new_id = self.world.next_id;
        let obj = copied.object;
        let layer_id = copied.layer;
        self.world.destroyed_instances.remove(&new_id);
        self.world.instances.insert(new_id, copied);
        self.world.order.push(new_id);
        self.world.push_object_instance(obj, new_id);
        self.world.add_active_counts(obj);
        self.world.next_id = self.world.next_id.max(new_id.saturating_add(1));
        if layer_id >= 0 {
            if let Some(target_layer) = self.world.layers.iter_mut().find(|l| l.id == layer_id) {
                if let LayerData::Instances(instances) = &mut target_layer.data {
                    instances.push(new_id);
                }
            }
        }
        if perform_event {
            self.dispatch(new_id, new_id, 0, 0, depth)?;
        }
        Ok(new_id)
    }

    fn create_events(&mut self, placement: Placement, depth: usize) -> Result<()> {
        self.create_events_with_vars(placement, None, depth)
    }

    fn create_events_with_vars(
        &mut self,
        placement: Placement,
        var_struct: Option<crate::value::Struct>,
        depth: usize,
    ) -> Result<()> {
        let id = placement.id;
        if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
            return Ok(());
        }
        self.dispatch(id, id, 14, 0, depth)?;
        if let Some(code) = placement.pre_create {
            if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
                return Ok(());
            }
            self.run_code(code, Context::instance(id), Vec::new(), depth)?;
        }
        if let Some(vars) = var_struct {
            if self.world.instances.contains_key(&id) && !self.world.pending_destroy.contains(&id) {
                let entries: Vec<(Arc<str>, Value)> = {
                    let borrowed = vars.borrow();
                    borrowed
                        .fields
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                };
                for (name, val) in entries {
                    self.world.set_instance_var(id, name, val)?;
                }
            }
        }
        if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
            return Ok(());
        }
        self.dispatch(id, id, 0, 0, depth)?;
        if let Some(code) = placement.creation {
            if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
                return Ok(());
            }
            self.run_code(code, Context::instance(id), Vec::new(), depth)?;
        }
        Ok(())
    }

    pub(crate) fn destroy_instance(
        &mut self,
        id: i32,
        run_destroy: bool,
        depth: usize,
    ) -> Result<()> {
        if !self.world.instances.contains_key(&id)
            || self.world.pending_destroy.contains(&id)
            || !self.world.destroying.insert(id)
        {
            return Ok(());
        }
        let result = (|| {
            if run_destroy {
                self.dispatch(id, id, 1, 0, depth)?;
            }
            self.dispatch(id, id, 12, 0, depth)
        })();
        self.world.destroying.remove(&id);
        result?;
        if self.world.pending_destroy.insert(id) && !self.world.deactivated.contains(&id) {
            if let Some(obj) = self.world.instances.get(&id).map(|i| i.object) {
                self.world.sub_active_counts(obj);
            }
        }
        if self.execution_depth == 0 {
            self.world.remove_destroyed();
        }
        Ok(())
    }

    #[inline]
    fn event(&self, object: i32, kind: u32, subtype: u32) -> Option<(usize, Arc<[usize]>)> {
        self.world
            .assets
            .objects
            .get(object as usize)?
            .resolved_events
            .get(&(kind, subtype))
            .map(|(owner, codes)| (*owner, codes.clone()))
    }

    #[inline]
    fn has_event(&self, object: i32, kind: u32, subtype: u32) -> bool {
        self.world
            .assets
            .objects
            .get(object as usize)
            .is_some_and(|obj| obj.resolved_events.contains_key(&(kind, subtype)))
    }

    pub(crate) fn dispatch(
        &mut self,
        id: i32,
        other: i32,
        kind: u32,
        subtype: u32,
        depth: usize,
    ) -> Result<()> {
        let Some(object) = self.world.instances.get(&id).map(|i| i.object) else {
            return Ok(());
        };
        let Some((owner, codes)) = self.event(object, kind, subtype) else {
            return Ok(());
        };
        let context = Context {
            this: Receiver::Instance(id),
            other: Receiver::Instance(other),
            event: Some((owner, kind, subtype)),
        };
        for &code in codes.iter() {
            self.run_code(code, context.clone(), Vec::new(), depth)?;
        }
        Ok(())
    }

    pub(crate) fn dispatch_from(
        &mut self,
        mut context: Context,
        object: i32,
        kind: u32,
        subtype: u32,
        depth: usize,
    ) -> Result<()> {
        if let Some((owner, codes)) = self.event(object, kind, subtype) {
            context.event = Some((owner, kind, subtype));
            for &code in codes.iter() {
                self.run_code(code, context.clone(), Vec::new(), depth)?;
            }
        }
        Ok(())
    }

    fn has_active_event_listener(&self, kind: u32, subtype: u32) -> bool {
        let Some(objs) = self.world.assets.event_objects.get(&(kind, subtype)) else {
            return false;
        };
        objs.iter()
            .any(|&obj| self.world.object_counts.get(obj).copied().unwrap_or(0) > 0)
    }

    fn collect_broadcast_targets(&self, kind: u32, subtype: u32, visible_only: bool) -> Vec<i32> {
        // For non-draw events, GameMaker dispatches per-object (in object index order, and in
        // creation order within each object). Iterating only objects registered for (kind, subtype)
        // with active instances also avoids scanning unrelated static room instances (walls, etc.).
        if kind != 8 {
            let mut list = Vec::new();
            if let Some(objs) = self.world.assets.event_objects.get(&(kind, subtype)) {
                for &obj in objs {
                    if self.world.object_counts.get(obj).copied().unwrap_or(0) == 0 {
                        continue;
                    }
                    if let Some(bucket) = self.world.object_instances.get(obj) {
                        for &id in bucket {
                            if !self.world.deactivated.contains(&id)
                                && !self.world.pending_destroy.contains(&id)
                                && (!visible_only
                                    || self
                                        .world
                                        .instances
                                        .get(&id)
                                        .is_some_and(|instance| instance.visible))
                            {
                                list.push(id);
                            }
                        }
                    }
                }
            }
            list
        } else {
            self.world
                .order
                .iter()
                .copied()
                .filter(|&id| {
                    !self.world.deactivated.contains(&id)
                        && !self.world.pending_destroy.contains(&id)
                        && self.world.instances.get(&id).is_some_and(|instance| {
                            (!visible_only || instance.visible)
                                && self.has_event(instance.object, kind, subtype)
                        })
                })
                .collect()
        }
    }

    #[inline]
    fn should_stop_tick_events(&self) -> bool {
        self.world.ended || self.world.restart_requested || self.world.next_room.is_some()
    }

    fn broadcast(&mut self, kind: u32, subtype: u32, visible_only: bool) -> Result<()> {
        if !self.has_active_event_listener(kind, subtype) {
            return Ok(());
        }
        let stop_on_room_change = !matches!((kind, subtype), (7, 2) | (7, 3) | (7, 4) | (7, 5));
        let targets = self.collect_broadcast_targets(kind, subtype, visible_only);
        for id in targets {
            if self.world.ended
                || self.world.restart_requested
                || (stop_on_room_change && self.world.next_room.is_some())
            {
                break;
            }
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            if kind == 8 {
                if let Some(instance) = self.world.instances.get(&id) {
                    if visible_only && !instance.visible {
                        continue;
                    }
                    self.world.render.draw_depth = self.world.instance_depth(instance);
                } else {
                    continue;
                }
            }
            self.dispatch(id, id, kind, subtype, 0)?;
        }
        Ok(())
    }

    pub fn tick(&mut self) -> Result<()> {
        if self.world.ended {
            return self.change_game_if_requested();
        }
        self.reset_budget();
        if self.world.restart_requested {
            self.restart_game_if_requested()?;
        }
        if let Some(next) = self.world.next_room.take() {
            self.change_room(next)?;
        }
        for (&id, instance) in self.world.instances.iter_mut() {
            if !self.world.deactivated.contains(&id) && !self.world.pending_destroy.contains(&id) {
                instance.xprevious = instance.x;
                instance.yprevious = instance.y;
            }
        }
        let t_tick = crate::profile::start();
        self.process_video()?;
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(3, 1, false)?;
            crate::profile::record(t, "tick.step_begin", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.process_time_sources()?;
            if !self.should_stop_tick_events() {
                self.process_alarms()?;
            }
            if !self.should_stop_tick_events() {
                self.process_keys()?;
            }
            crate::profile::record(t, "tick.alarms_keys", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(3, 0, false)?;
            crate::profile::record(t, "tick.step_normal", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.move_instances()?;
            crate::profile::record(t, "tick.move", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.process_collisions()?;
            crate::profile::record(t, "tick.collisions", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(3, 2, false)?;
            crate::profile::record(t, "tick.step_end", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            // Advance active layer sequences for this tick.
            {
                let fps = self.world.fps.max(1.0);
                let seq_keys: Vec<i32> = self.world.layer_sequences.keys().copied().collect();
                for k in seq_keys {
                    if let Some(mut inst) = self.world.layer_sequences.remove(&k) {
                        let asset = self
                            .world
                            .runtime_sequences
                            .get(&inst.sequence_id)
                            .or_else(|| {
                                usize::try_from(inst.sequence_id)
                                    .ok()
                                    .and_then(|i| self.world.assets.sequences.get(i))
                            });
                        inst.step(asset, fps);
                        self.world.layer_sequences.insert(k, inst);
                    }
                }
            }
            self.draw_frame()?;
            crate::profile::record(t, "tick.draw_frame", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.advance_animations()?;
            crate::profile::record(t, "tick.animations", 0);
        }
        let t = crate::profile::start();
        self.world.sync_audio_buses();
        self.world.audio.mix_frame(self.world.fps);
        crate::profile::record(t, "tick.audio", 0);
        crate::profile::record(t_tick, "tick.TOTAL", 0);
        self.world.pads.advance();
        self.world.input.end_tick();
        self.world.ticks += 1;
        if self.world.restart_requested {
            self.restart_game_if_requested()?;
        } else if let Some(next) = self.world.next_room.take() {
            self.change_room(next)?;
        }
        self.change_game_if_requested()?;
        Ok(())
    }

    fn process_video(&mut self) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dt_ms = self
                .world
                .delta_time_us
                .unwrap_or_else(|| 1_000_000.0 / self.world.fps.max(1.0))
                / 1000.0;
            // Temporarily move `video` out of `render` so `advance_desktop` can update video surfaces.
            let mut video = std::mem::take(&mut self.world.render.video);
            video.advance_desktop(dt_ms, |id, w, h| {
                self.world.render.ensure_video_surface(id, w, h)
            });
            self.world.render.video = video;
        }
        while let Some(event_type) = self.world.render.video.pending_events.pop_front() {
            if self.should_stop_tick_events() {
                break;
            }
            let mut map = crate::ds::DsMap::default();
            map.set(
                Value::Text(Arc::from("type")),
                Value::Text(Arc::from(event_type)),
            );
            let map_id = self.data.create(crate::ds::DataStructure::Map(map))?;
            let prev = self.world.async_load;
            self.world.async_load = map_id;
            let res = self.broadcast(7, 70, false);
            self.world.async_load = prev;
            self.data.destroy(map_id);
            res?;
        }
        Ok(())
    }

    fn process_alarms(&mut self) -> Result<()> {
        let mut to_fire: Vec<(i32, u32, i32)> = Vec::new();
        for &id in &self.world.order {
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            let Some(instance) = self.world.instances.get_mut(&id) else {
                continue;
            };
            let obj = instance.object;
            if let Some(arr) = &instance.alarm_array {
                let mut arr = arr.borrow_mut();
                for (index, slot) in arr.iter_mut().take(12).enumerate() {
                    let count = slot.id();
                    if count >= 0 {
                        *slot = Value::Int(if count <= 1 { -1 } else { count - 1 });
                        if count == 0 || count == 1 {
                            to_fire.push((id, index as u32, obj));
                        }
                    }
                }
            } else {
                for index in 0..12 {
                    let count = instance.alarm[index];
                    if count >= 0 {
                        instance.alarm[index] = if count <= 1 { -1 } else { count - 1 };
                        if count == 0 || count == 1 {
                            to_fire.push((id, index as u32, obj));
                        }
                    }
                }
            }
        }
        // GameMaker dispatches alarms by alarm index (0..12), then object index order,
        // preserving instance creation order within each object (stable sort).
        to_fire.sort_by_key(|&(_, index, obj)| (index, obj));
        for (id, index, _) in to_fire {
            if self.should_stop_tick_events() {
                break;
            }
            if !self.world.deactivated.contains(&id) && !self.world.pending_destroy.contains(&id) {
                self.dispatch(id, id, 2, index, 0)?;
            }
        }
        Ok(())
    }

    fn process_keys(&mut self) -> Result<()> {
        for kind in [5, 9, 10] {
            if self.should_stop_tick_events() {
                break;
            }
            let is_empty = match kind {
                9 => self.world.input.pressed.is_empty(),
                10 => self.world.input.released.is_empty(),
                _ => self.world.input.down.is_empty(),
            };
            let special = if is_empty { 0u32 } else { 1u32 };
            if self.has_active_event_listener(kind, special) {
                self.broadcast(kind, special, false)?;
                if self.should_stop_tick_events() {
                    break;
                }
            }
            if !is_empty {
                let codes: Vec<i32> = match kind {
                    9 => self.world.input.pressed.iter().copied().collect(),
                    10 => self.world.input.released.iter().copied().collect(),
                    _ => self.world.input.down.iter().copied().collect(),
                };
                for key in codes {
                    if self.should_stop_tick_events() {
                        break;
                    }
                    if self.has_active_event_listener(kind, key as u32) {
                        self.broadcast(kind, key as u32, false)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn move_instances(&mut self) -> Result<()> {
        let fps = self.world.fps;
        for layer in &mut self.world.layers {
            layer.advance(&self.world.assets.graphics, fps);
        }
        // Advance automatic particle systems without work when none exist
        if !self.world.render.part_systems.is_empty() {
            let auto_ids: Vec<i32> = self
                .world
                .render
                .part_systems
                .iter()
                .filter(|(_, s)| {
                    s.auto_update
                        && (!s.particles.is_empty()
                            || s.emitters
                                .values()
                                .any(|e| e.enabled && e.stream_type >= 0 && e.stream_count != 0))
                })
                .map(|(&id, _)| id)
                .collect();
            for sys_id in auto_ids {
                self.update_particle_system(sys_id);
            }
        }
        let mut path_ended = Vec::new();
        let paths = &self.world.assets.paths;
        let deactivated = &self.world.deactivated;
        let pending_destroy = &self.world.pending_destroy;
        for (&inst_id, instance) in self.world.instances.iter_mut() {
            if deactivated.contains(&inst_id) || pending_destroy.contains(&inst_id) {
                continue;
            }
            let mut h = instance.hspeed;
            let mut v = instance.vspeed;
            let friction = instance.friction;
            let gravity = instance.gravity;
            if friction != 0.0 && instance.speed != 0.0 {
                let next_speed = if instance.speed > 0.0 {
                    if instance.speed - friction > 0.0 {
                        instance.speed - friction
                    } else {
                        0.0
                    }
                } else if instance.speed + friction < 0.0 {
                    instance.speed + friction
                } else {
                    0.0
                };
                instance.speed = next_speed;
                let (sin, cos) = instance.direction.to_radians().sin_cos();
                h = cos * next_speed;
                v = -sin * next_speed;
                instance.hspeed = h;
                instance.vspeed = v;
            }
            if gravity != 0.0 {
                let (sin, cos) = instance.gravity_direction.to_radians().sin_cos();
                h += gravity * cos;
                v -= gravity * sin;
                instance.hspeed = h;
                instance.vspeed = v;
                instance.speed = h.hypot(v);
                if h != 0.0 || v != 0.0 {
                    instance.direction = (-v).atan2(h).to_degrees().rem_euclid(360.0);
                }
            }
            if h != 0.0 {
                instance.x += h;
            }
            if v != 0.0 {
                instance.y += v;
            }
            let path_id = instance.path_index;
            let path_speed = instance.path_speed;
            if path_id >= 0 && path_speed != 0.0 {
                if let Some(Some(path)) = paths.get(path_id as usize) {
                    let scale = instance.path_scale;
                    let len = path.length() * scale.abs();
                    if len > 0.0 {
                        instance.path_positionprevious = instance.path_position;
                        let mut pos = instance.path_position + path_speed / len;
                        let orientation = instance.path_orientation;
                        if path.closed {
                            pos = pos.rem_euclid(1.0);
                        } else if pos >= 1.0 {
                            match instance.path_endaction {
                                1 => pos = (pos - 1.0).rem_euclid(1.0), // path_action_restart
                                2 => {
                                    // path_action_continue: shift origin by full path span
                                    let p0 = path.sample(0.0);
                                    let p1 = path.sample(1.0);
                                    let delta = PathAsset::transform_point(
                                        p1,
                                        p0,
                                        [0.0, 0.0],
                                        scale,
                                        orientation,
                                    );
                                    instance.path_origin[0] += delta[0];
                                    instance.path_origin[1] += delta[1];
                                    pos = (pos - 1.0).rem_euclid(1.0);
                                }
                                3 => {
                                    // path_action_reverse
                                    pos = (2.0 - pos).clamp(0.0, 1.0);
                                    instance.path_speed = -path_speed;
                                }
                                _ => {
                                    pos = 1.0;
                                    instance.path_index = -1;
                                    path_ended.push((inst_id, instance.object));
                                }
                            }
                        } else if pos <= 0.0 {
                            match instance.path_endaction {
                                1 => pos = (1.0 + pos).rem_euclid(1.0),
                                2 => {
                                    let p0 = path.sample(0.0);
                                    let p1 = path.sample(1.0);
                                    let delta = PathAsset::transform_point(
                                        p0,
                                        p1,
                                        [0.0, 0.0],
                                        scale,
                                        orientation,
                                    );
                                    instance.path_origin[0] += delta[0];
                                    instance.path_origin[1] += delta[1];
                                    pos = (1.0 + pos).rem_euclid(1.0);
                                }
                                3 => {
                                    pos = (-pos).clamp(0.0, 1.0);
                                    instance.path_speed = -path_speed;
                                }
                                _ => {
                                    pos = 0.0;
                                    instance.path_index = -1;
                                    path_ended.push((inst_id, instance.object));
                                }
                            }
                        }
                        instance.path_position = pos;
                        let sampled = path.sample(pos);
                        let [px, py] = PathAsset::transform_point(
                            sampled,
                            instance.path_anchor,
                            instance.path_origin,
                            scale,
                            orientation,
                        );
                        let dx = px - instance.x;
                        let dy = py - instance.y;
                        instance.x = px;
                        instance.y = py;
                        if dx != 0.0 || dy != 0.0 {
                            instance.direction = (-dy).atan2(dx).to_degrees().rem_euclid(360.0);
                        }
                    }
                }
            }
        }
        for (inst_id, obj) in path_ended {
            if self.should_stop_tick_events() {
                return Ok(());
            }
            if self.has_event(obj, 7, 8) {
                self.dispatch(inst_id, inst_id, 7, 8, 0)?;
            }
        }
        Ok(())
    }

    fn advance_animations(&mut self) -> Result<()> {
        let fps = self.world.fps;
        let graphics = &self.world.assets.graphics;
        let deactivated = &self.world.deactivated;
        let pending_destroy = &self.world.pending_destroy;
        let mut anim_ended = Vec::new();
        for &inst_id in &self.world.order {
            if deactivated.contains(&inst_id) || pending_destroy.contains(&inst_id) {
                continue;
            }
            let Some(instance) = self.world.instances.get_mut(&inst_id) else {
                continue;
            };
            if let Some(sprite) = graphics
                .sprite(instance.sprite_index)
                .filter(|sprite| !sprite.frames.is_empty())
            {
                // GMS2 CInstance stores m_imageindex and m_imagespeed as 32-bit floats (f32).
                // Accumulating in f32 matches both:
                // - Ch4 Asgore (20 * 0.15_f32 = 3.0000005 -> floor 3, not 2.9999999999999991)
                // - Ch3 Roaring Knight droop_up (30 * 0.2_f32 = 5.9999986 < 6.0 -> stays on
                //   final upright frame 5 instead of wrapping to hunched frame 0).
                let frames = sprite.frames.len() as f32;
                if instance.image_speed != 0.0 {
                    let rate = match sprite.speed {
                        Some((speed, true)) => speed,
                        Some((speed, false)) => speed / fps,
                        None => 1.0,
                    };
                    let delta = (instance.image_speed * rate) as f32;
                    let index = (instance.image_index as f32) + delta;
                    if (delta > 0.0 && index >= frames) || (delta < 0.0 && index < 0.0) {
                        anim_ended.push((inst_id, instance.object));
                    }
                    let mut wrapped = index.rem_euclid(frames);
                    if wrapped >= frames {
                        wrapped = 0.0;
                    }
                    instance.image_index = f64::from(wrapped);
                } else {
                    let index = instance.image_index as f32;
                    if index >= frames || index < 0.0 {
                        // GMS2 wraps image_index into [0, image_number) at end of frame
                        // even when image_speed == 0 (e.g. obj_bullet_dice incrementing
                        // image_index manually in Draw_0 and reading floor(image_index)/4),
                        // without firing Animation End.
                        let mut wrapped = index.rem_euclid(frames);
                        if wrapped >= frames {
                            wrapped = 0.0;
                        }
                        instance.image_index = f64::from(wrapped);
                    }
                }
            } else if instance.image_speed != 0.0 {
                // GameMaker still advances image_index by image_speed when
                // sprite_index == -1 (e.g. obj_projector_footage drawing
                // spr_projector_footage with its own image_index).
                let index = (instance.image_index as f32) + (instance.image_speed as f32);
                instance.image_index = f64::from(index);
            }
        }
        for (inst_id, obj) in anim_ended {
            if self.should_stop_tick_events() {
                return Ok(());
            }
            if self.world.deactivated.contains(&inst_id)
                || self.world.pending_destroy.contains(&inst_id)
                || !self.world.instances.contains_key(&inst_id)
            {
                continue;
            }
            if self.has_event(obj, 7, 7) {
                self.dispatch(inst_id, inst_id, 7, 7, 0)?;
            }
        }
        Ok(())
    }

    fn process_collisions(&mut self) -> Result<()> {
        if !self.world.assets.any_collision_events || self.world.active_count < 2 {
            return Ok(());
        }
        // Only collect active instances whose object actually defines at least one collision event.
        let listeners: Vec<(i32, i32)> = self
            .world
            .order
            .iter()
            .copied()
            .filter_map(|id| {
                if self.world.deactivated.contains(&id)
                    || self.world.pending_destroy.contains(&id)
                {
                    return None;
                }
                let inst = self.world.instances.get(&id)?;
                let obj = self.world.assets.objects.get(inst.object as usize)?;
                if obj.collision_targets.is_empty() {
                    return None;
                }
                // Also verify at least one target object has active instances!
                let any_target = obj.collision_targets.iter().any(|&t| {
                    self.world
                        .ancestor_counts
                        .get(t as usize)
                        .copied()
                        .unwrap_or(0)
                        > 0
                });
                any_target.then_some((id, inst.object))
            })
            .collect();
        if listeners.is_empty() {
            return Ok(());
        }
        // Precompute bounds once for all active instances that could be collided with
        let mut candidates: Vec<(i32, i32, [f64; 4])> = Vec::new();
        for &id in &self.world.order {
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            if let Some(inst) = self.world.instances.get(&id) {
                if let Some(rect) = self.world.instance_bounds(inst, [inst.x, inst.y]) {
                    candidates.push((id, inst.object, rect));
                }
            }
        }
        let mut checks = 0;
        for (id, object) in listeners {
            if self.should_stop_tick_events() {
                break;
            }
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            let Some(rect) = self
                .world
                .instances
                .get(&id)
                .and_then(|a| self.world.instance_bounds(a, [a.x, a.y]))
            else {
                continue;
            };
            for &(other, other_obj, other_rect) in &candidates {
                if self.should_stop_tick_events() {
                    break;
                }
                if id == other {
                    continue;
                }
                if !overlaps(rect, other_rect) {
                    continue;
                }
                checks += 1;
                if checks > 1_000_000 {
                    return Err(Error::new("collision check budget exceeded"));
                }
                if self.world.pending_destroy.contains(&id)
                    || self.world.deactivated.contains(&id)
                    || !self.world.instances.contains_key(&id)
                {
                    break;
                }
                if self.world.pending_destroy.contains(&other)
                    || self.world.deactivated.contains(&other)
                    || !self.world.instances.contains_key(&other)
                {
                    continue;
                }
                let matched_target = self
                    .world
                    .assets
                    .objects
                    .get(other_obj as usize)
                    .and_then(|o| {
                        o.ancestors
                            .iter()
                            .copied()
                            .find(|&anc| self.has_event(object, 4, anc as u32))
                    });
                if let Some(target) = matched_target {
                    let collides = self
                        .world
                        .instances
                        .get(&id)
                        .zip(self.world.instances.get(&other))
                        .is_some_and(|(a, b)| {
                            self.world.instances_collide(a, [a.x, a.y], b, [b.x, b.y])
                        });
                    if collides {
                        self.dispatch(id, other, 4, target as u32, 0)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn draw_frame(&mut self) -> Result<()> {
        let window = self.window_size();
        let views = self.world.visible_viewports();
        let extent = port_extent(&views).unwrap_or(window);
        // In GameMaker Studio 2, application_surface is initialized once from the first room's
        // viewport extent and stays that size across room transitions unless surface_resize is called.
        let surface = *self.world.render.application_size.get_or_insert(extent);
        // When automatic application_surface drawing is active, present directly at `surface`
        // resolution (e.g. 640x480) and let the GPU/browser upscale cleanly instead of inflating
        // the CPU framebuffer to window_set_size (e.g. 1280x960).
        let present_size = if self.world.render.application_surface_enabled
            && self.world.render.application_surface_draw
        {
            surface
        } else {
            window
        };
        let t = crate::profile::start();
        self.world.start_frame(present_size, surface)?;
        if self.world.render.gpu_recording {
            self.world.render.gpu_frame.reset(present_size.0, present_size.1);
            self.world.render.gpu_frame.push_clear(0, present_size, [0.0, 0.0, 0.0, 1.0], true);
        }
        self.broadcast(8, 76, true)?;
        crate::profile::record(t, "draw.start_and_predraw", 0);
        if self.should_stop_tick_events() {
            self.world.render.reset_targets();
            self.world.drawing_to_window = false;
            return Ok(());
        }
        self.world.render.reset_targets();
        self.world.follow_camera_targets();
        let cam_ctx = crate::vm::Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: Some((0, 8, 0)),
        };
        let update_scripts: Vec<Value> = (0..8)
            .filter_map(|i| {
                let cam_id = self.world.view_camera(i);
                self.world
                    .render
                    .cameras
                    .get(&cam_id)
                    .and_then(|c| c.update_script.clone())
            })
            .collect();
        for script in update_scripts {
            if self.should_stop_tick_events() {
                break;
            }
            if let Some(script) = self.valid_script_callback(script) {
                self.call_value(script, Value::Undefined, &cam_ctx, Vec::new(), 0)?;
            }
        }
        let views = self.world.visible_viewports();
        let extent = port_extent(&views).unwrap_or(extent);
        self.world.drawing_to_window = self.world.canvas.is_none();
        let preserve = self
            .world
            .room_asset()
            .is_some_and(|room| room.preserve_display);
        if !preserve {
            if let Some(canvas) = self.world.canvas.as_mut() {
                canvas.clear(Color::BLACK, 0.0);
            }
        }
        self.world.render.current_shader = -1;
        for view in views {
            if self.should_stop_tick_events() {
                break;
            }
            let cam_id = self.world.view_camera(view.index);
            self.world.render.active_camera = cam_id;
            let (begin_script, end_script) = self
                .world
                .render
                .cameras
                .get(&cam_id)
                .map(|c| (c.begin_script.clone(), c.end_script.clone()))
                .unwrap_or((None, None));
            let view_surf = self.world.view_surface_id(view.index);
            let pushed_view_surf = view_surf >= 0 && self.world.render.set_target(view_surf);
            self.world.begin_view(&view, extent, pushed_view_surf);
            if let Some(script) = begin_script.and_then(|s| self.valid_script_callback(s)) {
                self.call_value(script, Value::Undefined, &cam_ctx, Vec::new(), 0)?;
            }
            if !self.should_stop_tick_events() {
                let t = crate::profile::start();
                self.broadcast(8, 72, true)?;
                crate::profile::record(t, "draw.draw_begin", 0);
            }
            if !self.should_stop_tick_events() {
                let t = crate::profile::start();
                self.draw_room_assets()?;
                crate::profile::record(t, "draw.room_assets", 0);
            }
            if !self.should_stop_tick_events() {
                let t = crate::profile::start();
                self.broadcast(8, 73, true)?;
                crate::profile::record(t, "draw.draw_end", 0);
            }
            if !self.should_stop_tick_events() {
                if let Some(script) = end_script.and_then(|s| self.valid_script_callback(s)) {
                    self.call_value(script, Value::Undefined, &cam_ctx, Vec::new(), 0)?;
                }
            }
            self.world.render.current_shader = -1;
            self.world.render.reset_targets();
        }
        self.world.render.current_shader = -1;
        self.world
            .variables
            .insert(Arc::from("view_current"), Value::Int(0));
        let t = crate::profile::start();
        self.world.finish_scene();
        crate::profile::record(t, "draw.finish_scene", 0);
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(8, 77, true)?;
            crate::profile::record(t, "draw.post_draw", 0);
        }
        if !self.should_stop_tick_events() {
            self.world.begin_gui();
            let t = crate::profile::start();
            for subtype in [74, 64, 75] {
                if self.should_stop_tick_events() {
                    break;
                }
                self.broadcast(8, subtype, true)?;
            }
            crate::profile::record(t, "draw.gui", 0);
        }
        self.world.render.reset_targets();
        if let Some(frame) = self.world.presented.as_mut() {
            frame.reset_projection();
            frame.make_opaque();
        }
        self.world.drawing_to_window = false;
        Ok(())
    }

    fn draw_room_assets(&mut self) -> Result<()> {
        enum Item {
            Layer(i32),
            Instance(i32),
            ParticleSystem(i32),
        }
        // Layers with custom scripts or shaders that own instances must group those
        // instances inside their begin/end script & shader brackets.
        let mut grouped_instance_layers: FxHashMap<i32, i32> = FxHashMap::default();
        let mut hidden_layers: FxHashSet<i32> = FxHashSet::default();
        for layer in &self.world.layers {
            if !layer.visible {
                hidden_layers.insert(layer.id);
                continue;
            }
            if matches!(layer.data, LayerData::Instances(_))
                && (layer.begin_script.is_some() || layer.end_script.is_some() || layer.shader >= 0)
            {
                grouped_instance_layers.insert(layer.id, layer.depth);
            }
        }
        let mut grouped_instances: FxHashMap<i32, Vec<i32>> = FxHashMap::default();
        // Tie-break bucket at identical depth (matches GMS2 CLayerManager insertion order):
        // 0 = dynamic depth-assigned instances (layer < 0 -> runtime managed layer inserted
        //     before/behind pre-existing IDE room layers of the same depth),
        // 1 = room layers & particle systems,
        // 2 = layer-owned instances (layer >= 0).
        let mut order: Vec<(f64, u8, u64, i32, Item)> =
            Vec::with_capacity(self.world.active_count + self.world.layers.len());
        for (&id, instance) in &self.world.instances {
            if !instance.visible
                || self.world.deactivated.contains(&id)
                || self.world.pending_destroy.contains(&id)
                || (instance.layer >= 0 && hidden_layers.contains(&instance.layer))
            {
                continue;
            }
            let depth = self.world.instance_depth(instance);
            if let Some(&layer_depth) = grouped_instance_layers.get(&instance.layer) {
                if (depth - f64::from(layer_depth)).abs() < 1e-6 {
                    grouped_instances.entry(instance.layer).or_default().push(id);
                    continue;
                }
            }
            let bucket = if instance.layer < 0 { 0 } else { 2 };
            order.push((depth, bucket, instance.depth_order, id, Item::Instance(id)));
        }
        for (layer_idx, layer) in self.world.layers.iter().enumerate() {
            let has_seq = self
                .world
                .layer_sequences
                .values()
                .any(|s| s.layer_id == layer.id);
            let has_fx = layer.fx.is_some() && layer.fx_enabled;
            if layer.visible
                && (layer.has_drawable_assets()
                    || layer.begin_script.is_some()
                    || layer.end_script.is_some()
                    || layer.shader >= 0
                    || has_seq
                    || has_fx)
            {
                order.push((
                    f64::from(layer.depth),
                    1,
                    layer_idx as u64,
                    layer.id,
                    Item::Layer(layer.id),
                ));
            }
        }
        for (&sys_id, sys) in &self.world.render.part_systems {
            if sys.auto_draw && !sys.particles.is_empty() {
                let depth = if sys.layer >= 0 {
                    if let Some(layer) = self.world.layers.iter().find(|l| l.id == sys.layer) {
                        if !layer.visible {
                            continue;
                        }
                        f64::from(layer.depth)
                    } else {
                        f64::from(sys.depth)
                    }
                } else {
                    f64::from(sys.depth)
                };
                order.push((depth, 1, 0, sys_id, Item::ParticleSystem(sys_id)));
            }
        }
        order.sort_unstable_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| match (&a.4, &b.4) {
                    (Item::Instance(_), Item::Instance(_)) | (Item::Layer(_), Item::Layer(_)) => {
                        b.2.cmp(&a.2).then_with(|| b.3.cmp(&a.3))
                    }
                    _ => a.3.cmp(&b.3),
                })
        });
        let layer_ctx = crate::vm::Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: Some((0, 8, 0)),
        };
        for (depth, _, _, _, item) in order {
            if self.should_stop_tick_events() {
                break;
            }
            self.world.render.draw_depth = depth;
            match item {
                Item::Layer(layer_id) => {
                    let Some((layer_shader, begin_script, end_script, has_assets)) = self
                        .world
                        .layers
                        .iter()
                        .find(|l| l.id == layer_id)
                        .filter(|l| l.visible)
                        .map(|l| {
                            (
                                l.shader,
                                l.begin_script.clone(),
                                l.end_script.clone(),
                                l.has_drawable_assets(),
                            )
                        })
                    else {
                        continue;
                    };
                    let prev_shader = self.world.render.current_shader;
                    if layer_shader >= 0 {
                        self.world.render.current_shader = layer_shader;
                    }
                    if let Some(script) = begin_script.and_then(|s| self.valid_script_callback(s)) {
                        self.call_value(script, Value::Undefined, &layer_ctx, Vec::new(), 0)?;
                    }
                    if has_assets && !self.should_stop_tick_events() {
                        if let Some(index) = self
                            .world
                            .layers
                            .iter()
                            .position(|l| l.id == layer_id && l.visible)
                        {
                            let world = &mut self.world;
                            let shader = crate::shaders::prepare_shader(
                                &world.assets.graphics,
                                &world.assets.shader_names,
                                &world.render,
                                world.canvas.as_ref(),
                            );
                            let screen = if world.drawing_to_window {
                                &mut world.presented
                            } else {
                                &mut world.canvas
                            };
                            if let Some(canvas) = world.render.draw_target(screen.as_mut()) {
                                let t_l = crate::profile::start();
                                world.layers[index].draw(
                                    &world.assets.graphics,
                                    canvas,
                                    world.ticks,
                                    world.fps,
                                    shader.as_ref(),
                                )?;
                                if t_l.is_some() {
                                    let kind = match &world.layers[index].data {
                                        LayerData::Background(_) => "layer.bg",
                                        LayerData::Assets { .. } => "layer.assets",
                                        LayerData::TileMap(_) => "layer.tilemap",
                                        LayerData::Instances(_) => "layer.inst_extras",
                                        LayerData::Empty => "layer.empty",
                                    };
                                    crate::profile::record(t_l, kind, 0);
                                }
                            }
                        }
                    }
                    // Render active sequences attached to this layer.
                    if !self.should_stop_tick_events() {
                        let seq_ids: Vec<i32> = self
                            .world
                            .layer_sequences
                            .iter()
                            .filter(|(_, s)| s.layer_id == layer_id)
                            .map(|(&id, _)| id)
                            .collect();
                        if !seq_ids.is_empty() {
                            let world = &mut self.world;
                            let screen = if world.drawing_to_window {
                                &mut world.presented
                            } else {
                                &mut world.canvas
                            };
                            if let Some(canvas) = world.render.draw_target(screen.as_mut()) {
                                for sid in seq_ids {
                                    if let Some(inst) = world.layer_sequences.get(&sid) {
                                        let asset = world
                                            .runtime_sequences
                                            .get(&inst.sequence_id)
                                            .or_else(|| {
                                                usize::try_from(inst.sequence_id)
                                                    .ok()
                                                    .and_then(|i| world.assets.sequences.get(i))
                                            });
                                        if let Some(asset) = asset {
                                            crate::sequences::draw_sequence_instance(
                                                inst,
                                                asset,
                                                &world.assets.graphics,
                                                canvas,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Apply layer FX filter if enabled on this layer.
                    if !self.should_stop_tick_events() {
                        let layer_fx = self
                            .world
                            .layers
                            .iter()
                            .find(|l| l.id == layer_id && l.visible && l.fx_enabled)
                            .and_then(|l| l.fx.clone());
                        if let Some(fx_val) = layer_fx {
                            let time_sec = (self.world.ticks as f64 / self.world.fps.max(1.0)) as f32;
                            let world = &mut self.world;
                            let screen = if world.drawing_to_window {
                                &mut world.presented
                            } else {
                                &mut world.canvas
                            };
                            if let Some(canvas) = world.render.draw_target(screen.as_mut()) {
                                crate::layer_fx::apply_layer_fx(canvas, &fx_val, time_sec);
                            }
                        }
                    }
                    if let Some(mut ids) = grouped_instances.remove(&layer_id) {
                        ids.sort_unstable_by(|a, b| {
                            let da = self.world.instances.get(a).map_or(0, |i| i.depth_order);
                            let db = self.world.instances.get(b).map_or(0, |i| i.depth_order);
                            db.cmp(&da).then_with(|| b.cmp(a))
                        });
                        for id in ids {
                            if self.should_stop_tick_events() {
                                break;
                            }
                            self.draw_single_instance(id)?;
                        }
                    }
                    if let Some(script) = end_script.and_then(|s| self.valid_script_callback(s)) {
                        if !self.should_stop_tick_events() {
                            self.call_value(script, Value::Undefined, &layer_ctx, Vec::new(), 0)?;
                        }
                    }
                    if layer_shader >= 0 {
                        self.world.render.current_shader = prev_shader;
                    }
                }
                Item::Instance(id) => {
                    self.draw_single_instance(id)?;
                }
                Item::ParticleSystem(sys_id) => {
                    self.draw_particle_system(sys_id);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn spawn_particles(
        &mut self,
        sys_id: i32,
        px: f64,
        py: f64,
        kind: i32,
        raw_count: i32,
        color_override: Option<u32>,
    ) {
        if raw_count == 0 {
            return;
        }
        let count = if raw_count < 0 {
            let denom = raw_count.unsigned_abs();
            if self.rng.next() % denom == 0 { 1 } else { 0 }
        } else {
            raw_count.min(2048) as usize
        };
        if count == 0 || !self.world.render.part_systems.contains_key(&sys_id) {
            return;
        }
        let pt = self
            .world
            .render
            .part_types
            .get(&kind)
            .cloned()
            .unwrap_or_default();
        let frame_count = if pt.sprite >= 0 {
            self.world
                .assets
                .graphics
                .sprite(pt.sprite)
                .map(|s| s.frames.len())
                .unwrap_or(1)
                .max(1)
        } else {
            1
        };
        let mut spawned = Vec::with_capacity(count);
        for _ in 0..count {
            let speed = pt.speed[0] + self.rng.unit() * (pt.speed[1] - pt.speed[0]);
            let dir = pt.dir[0] + self.rng.unit() * (pt.dir[1] - pt.dir[0]);
            let (s, c) = dir.to_radians().sin_cos();
            let life = (pt.life[0] + self.rng.unit() * (pt.life[1] - pt.life[0])).max(1.0);
            let same_size = pt.size_x == pt.size_y;
            let sx = pt.size_x[0] + self.rng.unit() * (pt.size_x[1] - pt.size_x[0]);
            let sy = if same_size {
                sx
            } else {
                pt.size_y[0] + self.rng.unit() * (pt.size_y[1] - pt.size_y[0])
            };
            let base_ang = pt.orient[0] + self.rng.unit() * (pt.orient[1] - pt.orient[0]);
            let angle = if pt.orient_relative {
                dir + base_ang
            } else {
                base_ang
            };
            let frame = if pt.sprite_random {
                (self.rng.next() as usize % frame_count) as f64
            } else {
                f64::from(pt.subimage)
            };
            let col = color_override.or_else(|| match pt.color_mode {
                crate::render_state::ParticleColorMode::Stops { .. } => None,
                crate::render_state::ParticleColorMode::Mix(c1, c2) => {
                    Some(lerp_bgr_u32(c1, c2, self.rng.unit()))
                }
                crate::render_state::ParticleColorMode::Rgb([r0, r1, g0, g1, b0, b1]) => {
                    let ch = |a: u8, b: u8, u: f64| -> u32 {
                        let lo = f64::from(a.min(b));
                        let hi = f64::from(a.max(b));
                        (lo + u * (hi - lo)).round().clamp(0.0, 255.0) as u32
                    };
                    let r = ch(r0, r1, self.rng.unit());
                    let g = ch(g0, g1, self.rng.unit());
                    let b = ch(b0, b1, self.rng.unit());
                    Some(r | (g << 8) | (b << 16))
                }
                crate::render_state::ParticleColorMode::Hsv([h0, h1, s0, s1, v0, v1]) => {
                    let ch = |a: u8, b: u8, u: f64| -> f64 {
                        let lo = f64::from(a.min(b));
                        let hi = f64::from(a.max(b));
                        (lo + u * (hi - lo)) / 255.0
                    };
                    let h = ch(h0, h1, self.rng.unit()) * 6.0;
                    let sat = ch(s0, s1, self.rng.unit());
                    let val = ch(v0, v1, self.rng.unit());
                    let c = val * sat;
                    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
                    let m = val - c;
                    let (r, g, b) = match (h.floor() as i32).rem_euclid(6) {
                        0 => (c, x, 0.0),
                        1 => (x, c, 0.0),
                        2 => (0.0, c, x),
                        3 => (0.0, x, c),
                        4 => (x, 0.0, c),
                        _ => (c, 0.0, x),
                    };
                    let to_u8 = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
                    Some(to_u8(r) | (to_u8(g) << 8) | (to_u8(b) << 16))
                }
            });
            spawned.push(crate::render_state::Particle {
                kind,
                x: px,
                y: py,
                vx: speed * c,
                vy: -speed * s,
                speed,
                dir,
                size_x: sx,
                size_y: sy,
                angle,
                color_override: col,
                frame,
                life,
                max_life: life,
            });
        }
        if let Some(sys) = self.world.render.part_systems.get_mut(&sys_id) {
            let cap = 8192usize.saturating_sub(sys.particles.len());
            sys.particles.extend(spawned.into_iter().take(cap));
        }
    }

    pub(crate) fn spawn_emitter_particles(
        &mut self,
        sys_id: i32,
        emitter_id: i32,
        kind: i32,
        raw_count: i32,
    ) {
        if raw_count == 0 {
            return;
        }
        let Some((rect, shape, distr)) = self
            .world
            .render
            .part_systems
            .get(&sys_id)
            .and_then(|s| s.emitters.get(&emitter_id))
            .map(|e| (e.rect, e.shape, e.distr))
        else {
            return;
        };
        let count = if raw_count < 0 {
            let denom = raw_count.unsigned_abs();
            if self.rng.next() % denom == 0 { 1 } else { 0 }
        } else {
            raw_count.min(2048) as usize
        };
        if count == 0 {
            return;
        }
        let [xmin, xmax, ymin, ymax] = rect;
        let cx = (xmin + xmax) * 0.5;
        let cy = (ymin + ymax) * 0.5;
        let rx = (xmax - xmin) * 0.5;
        let ry = (ymax - ymin) * 0.5;
        let sample_distr = |rng: &mut crate::builtins::Random| -> f64 {
            match distr {
                1 => {
                    // Gaussian-like bell centered at 0.5 in [0, 1]
                    (rng.unit() + rng.unit() + rng.unit()) / 3.0
                }
                2 => {
                    // Inverse Gaussian (biased toward edges 0 and 1)
                    let u = (rng.unit() + rng.unit() + rng.unit()) / 3.0;
                    if u < 0.5 { 0.5 - u } else { 1.5 - u }
                }
                _ => rng.unit(),
            }
        };
        for _ in 0..count {
            let (px, py) = match shape {
                1 => {
                    // ps_shape_ellipse
                    let a = self.rng.unit() * std::f64::consts::TAU;
                    let r = match distr {
                        1 => (self.rng.unit() + self.rng.unit()) * 0.5,
                        2 => 1.0 - (self.rng.unit() * self.rng.unit()),
                        _ => self.rng.unit().sqrt(),
                    };
                    (cx + a.cos() * rx * r, cy + a.sin() * ry * r)
                }
                2 => {
                    // ps_shape_diamond
                    let u = sample_distr(&mut self.rng) * 2.0 - 1.0;
                    let v = sample_distr(&mut self.rng) * 2.0 - 1.0;
                    (cx + (u + v) * 0.5 * rx, cy + (u - v) * 0.5 * ry)
                }
                3 => {
                    // ps_shape_line
                    let t = sample_distr(&mut self.rng);
                    (xmin + (xmax - xmin) * t, ymin + (ymax - ymin) * t)
                }
                _ => {
                    // ps_shape_rectangle
                    let tx = sample_distr(&mut self.rng);
                    let ty = sample_distr(&mut self.rng);
                    (xmin + (xmax - xmin) * tx, ymin + (ymax - ymin) * ty)
                }
            };
            self.spawn_particles(sys_id, px, py, kind, 1, None);
        }
    }

    pub(crate) fn update_particle_system(&mut self, sys_id: i32) {
        // 1. Process enabled streaming emitters
        let stream_jobs: Vec<(i32, i32, i32)> = {
            let Some(sys) = self.world.render.part_systems.get_mut(&sys_id) else {
                return;
            };
            let mut jobs = Vec::new();
            for (&em_id, em) in &mut sys.emitters {
                if !em.enabled || em.stream_type < 0 || em.stream_count == 0 {
                    continue;
                }
                if em.delay_left > 0.0 {
                    em.delay_left -= 1.0;
                    continue;
                }
                if em.interval_left > 0.0 {
                    em.interval_left -= 1.0;
                    continue;
                }
                jobs.push((em_id, em.stream_type, em.stream_count));
                if em.interval_max > 0.0 {
                    em.interval_left = em.interval_min
                        + self.rng.unit() * (em.interval_max - em.interval_min).max(0.0);
                }
            }
            jobs
        };
        for (em_id, kind, count) in stream_jobs {
            self.spawn_emitter_particles(sys_id, em_id, kind, count);
        }

        // 2. Advance existing particles & collect step/death spawns
        let mut child_spawns: Vec<(f64, f64, i32, i32)> = Vec::new();
        let fps = self.world.fps.max(1.0);
        if let Some(sys) = self.world.render.part_systems.get_mut(&sys_id) {
            let part_types = &self.world.render.part_types;
            let graphics = &self.world.assets.graphics;
            for p in &mut sys.particles {
                if let Some(pt) = part_types.get(&p.kind) {
                    if pt.speed[2] != 0.0 || pt.dir[2] != 0.0 {
                        p.speed = (p.speed + pt.speed[2]).max(0.0);
                        p.dir += pt.dir[2];
                        let (s, c) = p.dir.to_radians().sin_cos();
                        p.vx = p.speed * c;
                        p.vy = -p.speed * s;
                    }
                    if pt.gravity != 0.0 {
                        let (s, c) = pt.gravity_dir.to_radians().sin_cos();
                        p.vx += pt.gravity * c;
                        p.vy -= pt.gravity * s;
                        p.speed = p.vx.hypot(p.vy);
                        if p.speed > 1e-9 {
                            p.dir = (-p.vy).atan2(p.vx).to_degrees().rem_euclid(360.0);
                        }
                    }
                    p.x += p.vx;
                    p.y += p.vy;
                    p.size_x = (p.size_x + pt.size_x[2]).max(0.0);
                    p.size_y = (p.size_y + pt.size_y[2]).max(0.0);
                    if pt.orient_relative {
                        p.angle = p.dir + pt.orient[2];
                    } else {
                        p.angle += pt.orient[2];
                    }
                    if pt.sprite >= 0 && pt.sprite_animate {
                        if let Some(spr) = graphics.sprite(pt.sprite) {
                            let n = spr.frames.len().max(1) as f64;
                            if pt.sprite_stretch {
                                let t = (1.0 - p.life / p.max_life.max(1.0)).clamp(0.0, 1.0);
                                p.frame = (t * n).min(n - 1.0);
                            } else {
                                let rate = match spr.speed {
                                    Some((spd, true)) => spd,
                                    Some((spd, false)) => spd / fps,
                                    None => 1.0,
                                };
                                p.frame = (p.frame + rate).rem_euclid(n);
                            }
                        }
                    }
                    if pt.step_count != 0 && pt.step_type >= 0 && pt.step_type != p.kind {
                        child_spawns.push((p.x, p.y, pt.step_type, pt.step_count));
                    }
                } else {
                    p.x += p.vx;
                    p.y += p.vy;
                }
                p.life -= 1.0;
                if p.life <= 0.0 {
                    if let Some(pt) = part_types.get(&p.kind) {
                        if pt.death_count != 0 && pt.death_type >= 0 && pt.death_type != p.kind {
                            child_spawns.push((p.x, p.y, pt.death_type, pt.death_count));
                        }
                    }
                }
            }
            sys.particles.retain(|p| p.life > 0.0);
        }
        for (cx, cy, kind, count) in child_spawns {
            self.spawn_particles(sys_id, cx, cy, kind, count, None);
        }
    }

    pub(crate) fn draw_particle_system(&mut self, sys_id: i32) {
        let Some((sys_pos, old_to_new, particles)) = self
            .world
            .render
            .part_systems
            .get(&sys_id)
            .filter(|s| !s.particles.is_empty())
            .map(|s| (s.position, s.old_to_new, s.particles.clone()))
        else {
            return;
        };
        let part_types = self.world.render.part_types.clone();
        let saved_raster = self.world.render.raster;
        let iter: Box<dyn Iterator<Item = &crate::render_state::Particle>> = if old_to_new {
            Box::new(particles.iter())
        } else {
            Box::new(particles.iter().rev())
        };
        for p in iter {
            let pt = part_types.get(&p.kind);
            let t = (1.0 - p.life / p.max_life.max(1.0)).clamp(0.0, 1.0);
            let alpha = if let Some(pt) = pt {
                match pt.alpha_count {
                    1 => pt.alphas[0],
                    2 => pt.alphas[0] + (pt.alphas[1] - pt.alphas[0]) * t,
                    _ => {
                        if t < 0.5 {
                            pt.alphas[0] + (pt.alphas[1] - pt.alphas[0]) * (t * 2.0)
                        } else {
                            pt.alphas[1] + (pt.alphas[2] - pt.alphas[1]) * ((t - 0.5) * 2.0)
                        }
                    }
                }
            } else {
                (1.0 - t).clamp(0.0, 1.0)
            }
            .clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let color = p.color_override.unwrap_or_else(|| {
                pt.map(|pt| match pt.color_mode {
                    crate::render_state::ParticleColorMode::Stops { colors, count } => match count {
                        1 => colors[0],
                        2 => lerp_bgr_u32(colors[0], colors[1], t),
                        _ => {
                            if t < 0.5 {
                                lerp_bgr_u32(colors[0], colors[1], t * 2.0)
                            } else {
                                lerp_bgr_u32(colors[1], colors[2], (t - 0.5) * 2.0)
                            }
                        }
                    },
                    _ => 0x00ff_ffff,
                })
                .unwrap_or(0x00ff_ffff)
            });
            let additive = pt.is_some_and(|t| t.additive);
            if additive {
                self.world.render.raster.set_blend_mode(1);
            } else {
                self.world.render.raster = saved_raster;
            }
            let px = sys_pos[0] + p.x;
            let py = sys_pos[1] + p.y;
            let sx = p.size_x * pt.map(|t| t.scale[0]).unwrap_or(1.0);
            let sy = p.size_y * pt.map(|t| t.scale[1]).unwrap_or(1.0);
            if let Some(spr) = pt.map(|t| t.sprite).filter(|&s| s >= 0) {
                let mut style = default_sprite_draw([px, py]);
                style.id = spr;
                style.frame = p.frame;
                style.scale = [sx, sy];
                style.angle = p.angle;
                style.blend = Color(color & 0x00ff_ffff);
                style.alpha = alpha;
                let _ = self.world.paint_sprite(style);
            } else {
                let raster = self.world.render.raster_for_draw();
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.raster = raster;
                let shape = pt.map(|t| t.shape).unwrap_or(0);
                let col = Color(color & 0x00ff_ffff);
                let rx = (sx * 4.0).abs().max(0.5);
                let ry = (sy * 4.0).abs().max(0.5);
                match shape {
                    0 => {
                        // pt_shape_pixel
                        let hx = sx.abs().max(0.5) * 0.5;
                        let hy = sy.abs().max(0.5) * 0.5;
                        canvas.rectangle([px - hx, py - hy], [px + hx, py + hy], false, col, alpha);
                    }
                    2 => {
                        // pt_shape_square
                        canvas.rectangle([px - rx, py - ry], [px + rx, py + ry], false, col, alpha);
                    }
                    3 => {
                        // pt_shape_line
                        let (sn, cs) = p.angle.to_radians().sin_cos();
                        let dx = cs * rx * 1.5;
                        let dy = -sn * ry * 1.5;
                        canvas.line([px - dx, py - dy], [px + dx, py + dy], col, alpha);
                    }
                    5 | 6 => {
                        // pt_shape_circle / pt_shape_ring
                        canvas.ellipse_color(
                            [px - rx, py - ry],
                            [px + rx, py + ry],
                            true,
                            [col.rgba(alpha); 2],
                        );
                    }
                    4 | 8 | 9 | 13 => {
                        // pt_shape_star / flare / spark / snow
                        let (sn, cs) = p.angle.to_radians().sin_cos();
                        canvas.line(
                            [px - cs * rx, py + sn * ry],
                            [px + cs * rx, py - sn * ry],
                            col,
                            alpha,
                        );
                        canvas.line(
                            [px - sn * rx, py - cs * ry],
                            [px + sn * rx, py + cs * ry],
                            col,
                            alpha,
                        );
                    }
                    _ => {
                        // pt_shape_disk / sphere / explosion / cloud / smoke
                        let edge_col = if matches!(shape, 7 | 10 | 11 | 12) {
                            col.rgba(0.0)
                        } else {
                            col.rgba(alpha)
                        };
                        canvas.ellipse_color(
                            [px - rx, py - ry],
                            [px + rx, py + ry],
                            false,
                            [col.rgba(alpha), edge_col],
                        );
                    }
                }
                }
            }
        }
        self.world.render.raster = saved_raster;
    }

    fn draw_single_instance(&mut self, id: i32) -> Result<()> {
        if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
            return Ok(());
        }
        let Some(instance) = self.world.instances.get(&id) else {
            return Ok(());
        };
        if !instance.visible {
            return Ok(());
        }
        let t_inst = crate::profile::start();
        let inst_obj_id = instance.object;
        let inst_layer = instance.layer;
        if inst_layer >= 0
            && self
                .world
                .layers
                .iter()
                .any(|layer| layer.id == inst_layer && !layer.visible)
        {
            return Ok(());
        }
        let has_draw = self
            .world
            .assets
            .objects
            .get(instance.object as usize)
            .is_some_and(|o| o.has_draw_event);
        if has_draw {
            self.dispatch(id, id, 8, 0, 0)?;
        } else {
            self.world.paint_instance(id)?;
        }
        if t_inst.is_some() {
            let name = self
                .world
                .assets
                .objects
                .get(inst_obj_id as usize)
                .map(|o| o.name.as_ref())
                .unwrap_or("unknown");
            let key = if has_draw {
                format!("draw_obj.{name}")
            } else {
                "draw_obj.<default_sprite>".to_string()
            };
            crate::profile::record(t_inst, &key, 0);
        }
        Ok(())
    }
}

fn port_extent(views: &[ActiveView]) -> Option<(u32, u32)> {
    let mut size = [0.0_f64; 2];
    for view in views {
        for i in 0..2 {
            size[i] = size[i].max(view.port[i] + view.port[i + 2]);
        }
    }
    (size[0] > 0.0 && size[1] > 0.0).then(|| {
        let [w, h] = size.map(|v| v.ceil().min(8192.0) as u32);
        (w, h)
    })
}

fn launch_words(command: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = command.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if chars.peek() == Some(&'"') => {
                chars.next();
                word.push('"');
                started = true;
            }
            ch if ch.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            ch => {
                word.push(ch);
                started = true;
            }
        }
    }
    if quoted {
        return Err(Error::new("unterminated game_change argument"));
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

fn resolve_path_ci(base: &Path, relative: &str) -> Option<PathBuf> {
    let direct = base.join(relative);
    if crate::vfs::exists(&direct) {
        return Some(direct);
    }
    let mut current = base.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                current.push("..");
            }
            Component::Normal(part) => {
                let exact = current.join(part);
                if crate::vfs::exists(&exact) {
                    current = exact;
                } else {
                    let target = part.to_string_lossy().to_ascii_lowercase();
                    let matched = crate::vfs::read_dir_names(&current)
                        .ok()?
                        .into_iter()
                        .find(|name| name.to_ascii_lowercase() == target)?;
                    current = current.join(matched);
                }
            }
            _ => return None,
        }
    }
    Some(current)
}

#[cfg(test)]
mod tests {
    #[test]
    fn undefined_and_bool_selectors_do_not_match_object_zero() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_zero", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let id0 = vm.spawn(10.0, 20.0, 0, None, 0).unwrap();
        let ctx = Context::default();

        assert_eq!(vm.select(&Value::Int(0), &ctx).len(), 1);
        assert!(vm.select(&Value::Undefined, &ctx).is_empty());
        assert!(vm.select(&Value::Bool(false), &ctx).is_empty());
        assert!(vm.resolve_receiver(&Value::Undefined, &ctx).is_err());
        assert!(vm.resolve_receiver(&Value::Bool(false), &ctx).is_err());

        assert!(
            !vm.call_builtin("instance_exists", &ctx, vec![Value::Undefined], 0)
                .unwrap()
                .truth()
        );
        assert!(
            !vm.call_builtin("instance_exists", &ctx, vec![Value::Bool(false)], 0)
                .unwrap()
                .truth()
        );
        assert!(
            vm.call_builtin("instance_exists", &ctx, vec![Value::Int(0)], 0)
                .unwrap()
                .truth()
        );
        assert_eq!(
            vm.call_builtin("instance_number", &ctx, vec![Value::Undefined], 0)
                .unwrap()
                .id(),
            0
        );
        vm.call_builtin("instance_destroy", &ctx, vec![Value::Undefined], 0)
            .unwrap();
        vm.call_builtin("instance_destroy", &ctx, vec![Value::Bool(false)], 0)
            .unwrap();
        assert!(vm.world.instances.contains_key(&id0));
        assert!(!vm.world.pending_destroy.contains(&id0));
    }

    use super::*;
    use crate::room_layers::LayerSprite;

    fn empty_test_vm() -> Vm {
        Vm::new(Program {
            info: GameInfo {
                name: Arc::from("test"),
                display_name: Arc::from("test"),
                bytecode: 17,
                header_version: [2, 0, 0, 0],
                version: [2024, 0, 0, 0],
                width: 640,
                height: 480,
                last_instance: 100_000,
                room_order: vec![],
                fps: 30.0,
                game_id: 0,
            },
            strings: vec![],
            bodies: vec![],
            symbols: vec![],
            codes: vec![],
            chunks: std::collections::BTreeMap::new(),
            scripts: vec![],
            initializers: vec![],
            names: FxHashMap::default(),
        })
    }

    fn make_object(name: &str, step_code: Option<usize>) -> Object {
        let mut events = FxHashMap::default();
        if let Some(code) = step_code {
            events.insert((3, 0), vec![code]);
        }
        Object {
            name: Arc::from(name),
            sprite: -1,
            mask: -1,
            depth: 0,
            parent: -100,
            visible: true,
            solid: false,
            persistent: false,
            events,
            ancestors: Vec::new(),
            resolved_events: FxHashMap::default(),
            collision_targets: Vec::new(),
            has_draw_event: false,
        }
    }

    #[test]
    fn spriteless_distance_layers_and_shaders() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_a", None), make_object("obj_b", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.assets.shader_names.push(Arc::from("shd_shadowblend"));
        vm.world.ensure_count_tables();

        let id_a = vm.spawn(10.0, 20.0, 0, None, 0).unwrap();
        let _id_b = vm.spawn(13.0, 24.0, 1, None, 0).unwrap();
        let ctx = Context::instance(id_a);

        // Spriteless instances fall back to (x, y) for distance_to_point / distance_to_object.
        let d_pt = vm
            .call_builtin(
                "distance_to_point",
                &ctx,
                vec![Value::Real(13.0), Value::Real(24.0)],
                0,
            )
            .unwrap()
            .real();
        assert!((d_pt - 5.0).abs() < 1e-9, "d_pt={d_pt}");
        let d_obj = vm
            .call_builtin("distance_to_object", &ctx, vec![Value::Int(1)], 0)
            .unwrap()
            .real();
        assert!((d_obj - 5.0).abs() < 1e-9, "d_obj={d_obj}");

        // layer_element_move transfers a LayerSprite onto an Instances layer via extra_sprites.
        let elem_id = ELEMENT_ID_BASE + 1;
        let mut assets_layer = Layer::empty(10, Arc::from("Assets"), 100);
        assets_layer.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: elem_id,
                name: Arc::from("spr_elem"),
                sprite: 0,
                position: [42.0, 84.0],
                scale: [1.0, 1.0],
                tint: 0xff_ff_ff_ff,
                speed: 1.0,
                per_step: false,
                frame: 0.0,
                angle: 0.0,
            }],
        };
        let mut inst_layer = Layer::empty(20, Arc::from("Instances"), -50);
        inst_layer.data = LayerData::Instances(vec![id_a]);
        vm.world.layers = vec![assets_layer, inst_layer];

        vm.call_builtin(
            "layer_element_move",
            &ctx,
            vec![Value::Int(elem_id), Value::Int(20)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("layer_get_element_layer", &ctx, vec![Value::Int(elem_id)], 0)
                .unwrap()
                .id(),
            20
        );
        assert_eq!(
            vm.call_builtin("layer_get_element_type", &ctx, vec![Value::Int(elem_id)], 0)
                .unwrap()
                .id(),
            4
        );
        assert_eq!(
            vm.call_builtin("layer_sprite_get_x", &ctx, vec![Value::Int(elem_id)], 0)
                .unwrap()
                .real(),
            42.0
        );
        let elems = vm
            .call_builtin("layer_get_all_elements", &ctx, vec![Value::Int(20)], 0)
            .unwrap();
        if let Value::Array(items) = elems {
            let ids: Vec<i32> = items.borrow().iter().map(Value::id).collect();
            assert!(ids.contains(&id_a) && ids.contains(&elem_id));
        } else {
            panic!("expected array from layer_get_all_elements");
        }

        // layer_script_begin / layer_script_end round-trip.
        vm.call_builtin(
            "layer_script_begin",
            &ctx,
            vec![Value::Int(20), Value::Int(10001)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "layer_script_end",
            &ctx,
            vec![Value::Int(20), Value::Int(10002)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("layer_get_script_begin", &ctx, vec![Value::Int(20)], 0)
                .unwrap()
                .id(),
            10001
        );
        assert_eq!(
            vm.call_builtin("layer_get_script_end", &ctx, vec![Value::Int(20)], 0)
                .unwrap()
                .id(),
            10002
        );

        // Shader support flags and integer uniform setter.
        assert!(vm
            .call_builtin("shaders_are_supported", &ctx, vec![], 0)
            .unwrap()
            .truth());
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(99)], 0)
            .unwrap()
            .truth());
        let u = vm
            .call_builtin(
                "shader_get_uniform",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_flag"))],
                0,
            )
            .unwrap();
        vm.call_builtin("shader_set_uniform_i", &ctx, vec![u, Value::Int(3)], 0)
            .unwrap();
        assert_eq!(vm.world.render.uniform_f(0, "u_flag"), Some(&[3.0][..]));
    }

    #[test]
    fn broadcast_dispatches_in_object_index_order_and_tracks_lifecycle() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![
            make_object("obj_early", Some(0)),
            make_object("obj_late", Some(0)),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Spawn obj_late (1) before obj_early (0), mirroring a cutscene controller spawning a readable.
        let late_id = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        let early_id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        assert_eq!(
            vm.collect_broadcast_targets(3, 0, false),
            vec![early_id, late_id]
        );

        // Deactivation hides from broadcast; reactivation restores in object order.
        vm.world.deactivate_instance(early_id);
        assert_eq!(vm.collect_broadcast_targets(3, 0, false), vec![late_id]);
        vm.world.activate_instance(early_id);
        assert_eq!(
            vm.collect_broadcast_targets(3, 0, false),
            vec![early_id, late_id]
        );

        // instance_change moves the instance between object buckets.
        vm.world.change_instance_object(late_id, 0);
        assert_eq!(
            vm.collect_broadcast_targets(3, 0, false),
            vec![early_id, late_id]
        );

        // Destruction removes it from object buckets on cleanup.
        vm.destroy_instance(early_id, false, 0).unwrap();
        vm.world.remove_destroyed();
        assert_eq!(vm.collect_broadcast_targets(3, 0, false), vec![late_id]);
    }

    #[test]
    fn process_alarms_dispatches_by_alarm_index_then_object_index_order() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.symbols = vec![Symbol {
            name: Arc::from("last_alarm"),
            scope: Some(-5),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        }];
        let make_set_global = |val: i16| {
            vec![
                Instruction {
                    address: 0,
                    opcode: Opcode::PushShort,
                    first: Type::Short,
                    second: Type::Real,
                    immediate: val,
                    extra: 0,
                    comparison: 0,
                    operand: 0,
                    target: None,
                    symbol: None,
                    local_slot: u16::MAX,
                },
                Instruction {
                    address: 0,
                    opcode: Opcode::Store,
                    first: Type::Variable,
                    second: Type::Int,
                    immediate: -5,
                    extra: 0,
                    comparison: 0,
                    operand: 0xa000_0000,
                    target: None,
                    symbol: Some(0),
                    local_slot: u16::MAX,
                },
            ]
        };
        let make_code = |name: &str, body_idx: usize| Code {
            name: Arc::from(name),
            body: body_idx,
            offset: 0,
            byte_len: 0,
            entry: 0,
            locals: 0,
            arguments: 0,
            fast_locals: 0,
        };
        vm.program.bodies = vec![
            Body {
                instructions: make_set_global(1),
            },
            Body {
                instructions: make_set_global(2),
            },
        ];
        vm.program.codes = vec![make_code("alarm_early", 0), make_code("alarm_late", 1)];

        let mut obj_early = make_object("obj_early", None);
        obj_early.events.insert((2, 0), vec![0]);
        let mut obj_late = make_object("obj_late", None);
        obj_late.events.insert((2, 0), vec![1]);
        vm.world.assets.objects = vec![obj_early, obj_late];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Spawn obj_late (1) BEFORE obj_early (0), mirroring obj_choicer_neo vs newly created obj_dialoguer.
        let late_id = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        let early_id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world.instances.get_mut(&late_id).unwrap().alarm[0] = 1;
        vm.world.instances.get_mut(&early_id).unwrap().alarm[0] = 1;

        vm.reset_budget();
        vm.process_alarms().unwrap();
        assert_eq!(
            vm.globals.get("last_alarm").map(Value::id),
            Some(2),
            "Alarm_0 must dispatch in object-index order (obj_early before obj_late)"
        );
    }

    #[test]
    fn room_goto_skips_remaining_frame_events_before_transition() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str, scope: Option<i32>, target: CallTarget| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: target,
        };
        // Symbols: 0=interact, 1=after_goto, 2=room_end_ran, 3=room_start_ran, 4=room_goto
        vm.program.symbols = vec![
            sym("interact", Some(-5), CallTarget::Builtin),
            sym("after_goto", Some(-5), CallTarget::Builtin),
            sym("room_end_ran", Some(-5), CallTarget::Builtin),
            sym("room_start_ran", Some(-5), CallTarget::Builtin),
            sym("room_goto", None, CallTarget::Builtin),
        ];
        let push_short = |val: i16| Instruction {
            address: 0,
            opcode: Opcode::PushShort,
            first: Type::Short,
            second: Type::Real,
            immediate: val,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: None,
            local_slot: u16::MAX,
        };
        let store_global = |sym_idx: usize| Instruction {
            address: 0,
            opcode: Opcode::Store,
            first: Type::Variable,
            second: Type::Int,
            immediate: -5,
            extra: 0,
            comparison: 0,
            operand: 0xa000_0000,
            target: None,
            symbol: Some(sym_idx),
            local_slot: u16::MAX,
        };
        let call_builtin = |sym_idx: usize, argc: i16| Instruction {
            address: 0,
            opcode: Opcode::Call,
            first: Type::Int,
            second: Type::Real,
            immediate: argc,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: Some(sym_idx),
            local_slot: u16::MAX,
        };
        let discard = Instruction {
            address: 0,
            opcode: Opcode::Discard,
            first: Type::Variable,
            second: Type::Real,
            immediate: 0,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: None,
            local_slot: u16::MAX,
        };
        let conv_var = Instruction {
            address: 0,
            opcode: Opcode::Conv,
            first: Type::Int,
            second: Type::Variable,
            immediate: 0,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: None,
            local_slot: u16::MAX,
        };
        let add_code = |vm: &mut Vm, name: &str, instructions: Vec<Instruction>| -> usize {
            let body_idx = vm.program.bodies.len();
            vm.program.bodies.push(Body { instructions });
            let code_idx = vm.program.codes.len();
            vm.program.codes.push(Code {
                name: Arc::from(name),
                locals: 0,
                arguments: 0,
                offset: 0,
                byte_len: 0,
                body: body_idx,
                entry: 0,
                fast_locals: 0,
            });
            code_idx
        };

        // Code 0 (Alarm 0): global.interact = 3; room_goto(1); global.after_goto = 1;
        let alarm_code = add_code(
            &mut vm,
            "alarm_goto",
            vec![
                push_short(3),
                store_global(0),
                push_short(1),
                conv_var,
                call_builtin(4, 1),
                discard,
                push_short(1),
                store_global(1),
            ],
        );
        // Code 1 (End Step / Step 2): global.interact = 1; (must NOT run after Alarm 0 called room_goto!)
        let end_step_code = add_code(&mut vm, "end_step_lock", vec![push_short(1), store_global(0)]);
        // Code 2 (Room End): global.room_end_ran = 1;
        let room_end_code = add_code(&mut vm, "room_end", vec![push_short(1), store_global(2)]);
        // Code 3 (Room Start): global.room_start_ran = 1;
        let room_start_code = add_code(&mut vm, "room_start", vec![push_short(1), store_global(3)]);

        let mut delayer = make_object("obj_script_delayed", None);
        delayer.events.insert((2, 0), vec![alarm_code]);
        let mut controller = make_object("obj_church_ctrl", None);
        controller.events.insert((3, 2), vec![end_step_code]);
        controller.events.insert((7, 5), vec![room_end_code]);
        let mut target_obj = make_object("obj_target", None);
        target_obj.events.insert((7, 4), vec![room_start_code]);

        vm.world.assets.objects = vec![delayer, controller, target_obj];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let make_room = |name: &str, placements: Vec<Placement>| Room {
            name: Arc::from(name),
            width: 640,
            height: 480,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements,
            layers: Vec::new(),
            views_enabled: false,
            views: Vec::new(),
        };
        let place = |obj: i32, id: i32| Placement {
            obj,
            id,
            position: [0.0, 0.0],
            scale: [1.0, 1.0],
            rotation: 0.0,
            color: 0xff_ff_ff_ff,
            image_index: 0.0,
            image_speed: 1.0,
            pre_create: None,
            creation: None,
            depth: None,
            layer: None,
        };
        vm.world.assets.rooms = vec![
            make_room("rm_start", vec![place(0, 100_001), place(1, 100_002)]),
            make_room("rm_dest", vec![place(2, 100_003)]),
        ];
        vm.program.info.room_order = vec![0, 1];
        vm.start_game().unwrap();
        vm.world
            .instances
            .get_mut(&100_001)
            .unwrap()
            .set_alarm(0, 1);

        vm.tick().unwrap();

        assert_eq!(vm.world.room, 1, "room_goto should transition at end of tick");
        assert_eq!(
            vm.globals.get("after_goto").map(Value::id),
            Some(1),
            "code after room_goto in the same event must still run"
        );
        assert_eq!(
            vm.globals.get("interact").map(Value::id),
            Some(3),
            "End Step of old room must NOT run after Alarm 0 requested room_goto"
        );
        assert_eq!(vm.globals.get("room_end_ran").map(Value::id), Some(1));
        assert_eq!(vm.globals.get("room_start_ran").map(Value::id), Some(1));
    }

    #[test]
    fn shader_is_compiled_matches_prepared_shader_support_before_shader_set() {
        let mut vm = empty_test_vm();
        vm.world.assets.shader_names = vec![
            Arc::from("shd_invert"),
            Arc::from("shd_unimplemented_custom"),
            Arc::from("shd_default"),
        ];
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };

        // Check shader_exists and shader_is_compiled BEFORE any shader_set call.
        assert!(vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());

        // Unimplemented resource exists in SHDR but is NOT compiled.
        assert!(vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(1)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(1)], 0)
            .unwrap()
            .truth());

        // Pass-through default shader is supported.
        assert!(vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(2)], 0)
            .unwrap()
            .truth());
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(2)], 0)
            .unwrap()
            .truth());

        // Out-of-bounds and negative IDs neither exist nor compile.
        assert!(!vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(-1)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(-1)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(99)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(99)], 0)
            .unwrap()
            .truth());

        // Pixel test with shd_invert after shader_set.
        let mut spr_canvas = Canvas::new(1, 1).unwrap();
        spr_canvas.plot(0, 0, [10, 40, 200, 255]);
        let spr_id = vm
            .world
            .assets
            .graphics
            .new_sprite(spr_canvas, [0.0, 0.0])
            .unwrap();
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(1), Value::Int(1)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
            .unwrap();
        vm.call_builtin("shader_set", &ctx, vec![Value::Int(0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![
                Value::Int(spr_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("shader_reset", &ctx, vec![], 0).unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(0, 0),
            [245, 215, 55, 255]
        );
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn auto_transpiled_unknown_glsl_shader_renders_on_gpu() {
        let mut vm = empty_test_vm();
        let vs = r#"
            attribute vec3 in_Position;
            attribute vec4 in_Colour;
            attribute vec2 in_TextureCoord;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                gl_Position = gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * vec4(in_Position, 1.0);
                v_vColour = in_Colour;
                v_vTexcoord = in_TextureCoord;
            }
        "#;
        let fs = r#"
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            uniform vec3 u_tint;
            uniform float u_mix;
            uniform sampler2D u_mask;
            void main() {
                vec4 base = texture2D(gm_BaseTexture, v_vTexcoord) * v_vColour;
                float m = texture2D(u_mask, v_vTexcoord).r;
                base.rgb = mix(base.rgb, u_tint, u_mix * m);
                gl_FragColor = base;
            }
        "#;
        vm.world.assets.shader_names = vec![Arc::from("shd_chapter7_custom_fx")];
        vm.world.assets.shader_sources = vec![crate::shader_transpiler::RawShaderSource {
            name: "shd_chapter7_custom_fx".into(),
            kind: 1,
            glsl_es_vertex: vs.into(),
            glsl_es_fragment: fs.into(),
            ..Default::default()
        }];

        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };

        // Unknown shader name with valid GLSL ES source must report compiled = true.
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());

        // Create a 4x4 sprite (solid [40, 80, 200, 255]) and a 4x4 mask surface (solid R=255).
        let mut spr_canvas = Canvas::new(4, 4).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                spr_canvas.plot(x, y, [40, 80, 200, 255]);
            }
        }
        let spr_id = vm
            .world
            .assets
            .graphics
            .new_sprite(spr_canvas, [0.0, 0.0])
            .unwrap();
        let mask_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0)
            .unwrap();
        vm.world
            .surface_mut(mask_surf.id())
            .unwrap()
            .clear(Color(0x0000_00ff), 1.0); // R=255, G=0, B=0, A=255

        let dst_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0)
            .unwrap();

        let u_tint = vm
            .call_builtin(
                "shader_get_uniform",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_tint"))],
                0,
            )
            .unwrap();
        let u_mix = vm
            .call_builtin(
                "shader_get_uniform",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_mix"))],
                0,
            )
            .unwrap();
        let u_mask = vm
            .call_builtin(
                "shader_get_sampler_index",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_mask"))],
                0,
            )
            .unwrap();
        let mask_tex = vm
            .call_builtin("surface_get_texture", &ctx, vec![mask_surf], 0)
            .unwrap();

        vm.call_builtin("surface_set_target", &ctx, vec![dst_surf.clone()], 0)
            .unwrap();
        vm.call_builtin("shader_set", &ctx, vec![Value::Int(0)], 0)
            .unwrap();
        vm.call_builtin(
            "shader_set_uniform_f",
            &ctx,
            vec![u_tint, Value::Real(1.0), Value::Real(0.0), Value::Real(0.0)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "shader_set_uniform_f",
            &ctx,
            vec![u_mix, Value::Real(0.5)],
            0,
        )
        .unwrap();
        vm.call_builtin("texture_set_stage", &ctx, vec![u_mask, mask_tex], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![
                Value::Int(spr_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("shader_reset", &ctx, vec![], 0).unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();

        // Expected: mix([40, 80, 200], [255, 0, 0], 0.5 * 1.0) = [148, 40, 100, 255]
        let px = vm.world.surface(dst_surf.id()).unwrap().pixel(2, 2);
        assert!(
            (px[0] as i32 - 148).abs() <= 2
                && (px[1] as i32 - 40).abs() <= 2
                && (px[2] as i32 - 100).abs() <= 2
                && px[3] == 255,
            "unexpected GPU-shaded pixel: {px:?}"
        );
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn gpu_transpiled_shd_hue_matches_cpu_reference() {
        let vs = r#"
            attribute vec3 in_Position;
            attribute vec4 in_Colour;
            attribute vec2 in_TextureCoord;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                gl_Position = gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * vec4(in_Position, 1.0);
                v_vColour = in_Colour;
                v_vTexcoord = in_TextureCoord;
            }
        "#;
        let fs = r#"
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            uniform float u_Position;
            const mat3 rgb2yiq = mat3(0.299, 0.587, 0.114, 0.595716, -0.274453, -0.321263, 0.211456, -0.522591, 0.311135);
            const mat3 yiq2rgb = mat3(1.0, 0.9563, 0.6210, 1.0, -0.2721, -0.6474, 1.0, -1.1070, 1.7046);
            void main() {
                vec4 tColor = texture2D(gm_BaseTexture, v_vTexcoord);
                vec3 yColor = (tColor.rgb * v_vColour.rgb) * rgb2yiq;
                float originalHue = atan(yColor.b, yColor.g);
                float finalHue = originalHue + u_Position;
                float chroma = sqrt(yColor.b * yColor.b + yColor.g * yColor.g);
                vec3 yFinalColor = vec3(yColor.r, chroma * cos(finalHue), chroma * sin(finalHue));
                gl_FragColor = vec4(yFinalColor * yiq2rgb, tColor.a * v_vColour.a);
            }
        "#;

        let run_case = |force_gpu: bool| -> [u8; 4] {
            let mut vm = empty_test_vm();
            vm.world.assets.shader_names = vec![Arc::from("shd_hue")];
            vm.world.assets.shader_sources = vec![crate::shader_transpiler::RawShaderSource {
                name: "shd_hue".into(),
                kind: 1,
                glsl_es_vertex: vs.into(),
                glsl_es_fragment: fs.into(),
                ..Default::default()
            }];
            vm.set_force_gpu_shaders(force_gpu);
            let ctx = Context {
                this: crate::vm::Receiver::Global,
                other: crate::vm::Receiver::Global,
                event: None,
            };
            let mut spr = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    spr.plot(x, y, [210, 90, 45, 255]);
                }
            }
            let spr_id = vm.world.assets.graphics.new_sprite(spr, [0.0, 0.0]).unwrap();
            let surf = vm
                .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0)
                .unwrap();
            let u_pos = vm
                .call_builtin(
                    "shader_get_uniform",
                    &ctx,
                    vec![Value::Int(0), Value::Text(Arc::from("u_Position"))],
                    0,
                )
                .unwrap();
            vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
                .unwrap();
            vm.call_builtin("shader_set", &ctx, vec![Value::Int(0)], 0)
                .unwrap();
            vm.call_builtin("shader_set_uniform_f", &ctx, vec![u_pos, Value::Real(1.25)], 0)
                .unwrap();
            vm.call_builtin(
                "draw_sprite",
                &ctx,
                vec![Value::Int(spr_id), Value::Int(0), Value::Real(0.0), Value::Real(0.0)],
                0,
            )
            .unwrap();
            vm.call_builtin("shader_reset", &ctx, vec![], 0).unwrap();
            vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
                .unwrap();
            vm.world.surface(surf.id()).unwrap().pixel(2, 2)
        };

        let cpu_px = run_case(false);
        let gpu_px = run_case(true);
        for c in 0..4 {
            assert!(
                (cpu_px[c] as i32 - gpu_px[c] as i32).abs() <= 2,
                "CPU {cpu_px:?} vs GPU {gpu_px:?} mismatch on channel {c}"
            );
        }
    }

    #[test]
    fn gamepad_vibration_and_led_feedback_round_trip() {
        let mut vm = empty_test_vm();
        vm.enable_gamepads();
        vm.update_gamepad(0, "TestPad", [0.0; 16], [0.0; 4]);
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        vm.call_builtin(
            "gamepad_set_vibration",
            &ctx,
            vec![Value::Int(0), Value::Real(0.75), Value::Real(0.25)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "gamepad_set_color",
            &ctx,
            vec![Value::Int(0), Value::Int(0x0033_2211)],
            0,
        )
        .unwrap();
        assert_eq!(vm.gamepad_vibration(0), (0.75, 0.25));
        assert_eq!(
            vm.take_gamepad_feedback(0),
            (Some((0.75, 0.25)), Some([0x11, 0x22, 0x33]))
        );
        // Dirty flags cleared after reading.
        assert_eq!(vm.take_gamepad_feedback(0), (None, None));
        vm.stop_gamepad_vibration();
        assert_eq!(vm.gamepad_vibration(0), (0.0, 0.0));
        assert_eq!(vm.take_gamepad_feedback(0), (Some((0.0, 0.0)), None));
    }

    #[test]
    fn audio_bus_and_dsp_effects_process_audio() {
        let mut vm = empty_test_vm();
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let bus = vm.call_builtin("audio_bus_create", &ctx, vec![], 0).unwrap();
        let mut params = crate::value::FxHashMap::default();
        params.insert(Arc::from("gain"), Value::Real(0.25));
        let ef_gain = vm
            .call_builtin(
                "audio_effect_create",
                &ctx,
                vec![Value::Int(2), Value::object(params)],
                0,
            )
            .unwrap();
        if let Value::Struct(bs) = &bus {
            if let Some(Value::Array(effs)) = bs.borrow().get("effects").cloned() {
                effs.borrow_mut()[0] = ef_gain;
            }
        }
        let em = vm
            .call_builtin("audio_emitter_create", &ctx, vec![], 0)
            .unwrap();
        vm.call_builtin("audio_emitter_bus", &ctx, vec![em.clone(), bus.clone()], 0)
            .unwrap();
        let assigned = vm
            .call_builtin("audio_emitter_get_bus", &ctx, vec![em.clone()], 0)
            .unwrap();
        assert_eq!(World::audio_bus_id(&assigned), World::audio_bus_id(&bus));
        let emitters = vm
            .call_builtin("audio_bus_get_emitters", &ctx, vec![bus.clone()], 0)
            .unwrap();
        if let Value::Array(arr) = emitters {
            assert_eq!(arr.borrow().len(), 1);
            assert_eq!(arr.borrow()[0].id(), em.id());
        } else {
            panic!("expected array");
        }

        // Verify DSP Gain/LPF2 processing directly on Mixer output via audio_bus_main.
        let main_bus = vm.world.get_builtin_var("audio_bus_main").unwrap();
        assert_eq!(World::audio_bus_id(&main_bus), 0);
        let ef_lpf = vm
            .call_builtin("audio_effect_create", &ctx, vec![Value::Int(4)], 0)
            .unwrap();
        if let Value::Struct(ms) = &main_bus {
            ms.borrow_mut().insert(Arc::from("gain"), Value::Real(0.5));
            if let Some(Value::Array(effs)) = ms.borrow().get("effects").cloned() {
                effs.borrow_mut()[0] = ef_lpf;
            }
        }
        vm.world.sync_audio_buses();

        // Clear bus emitters moves emitter back to main bus (0).
        vm.call_builtin("audio_bus_clear_emitters", &ctx, vec![bus], 0)
            .unwrap();
        assert_eq!(vm.world.audio.emitter_get_bus(em.id()), 0);
    }

    #[test]
    fn delta_time_reflects_explicit_intervals_and_fixed_headless_fallback() {
        let mut vm = empty_test_vm();
        vm.world.fps = 30.0;
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let read_dt = |vm: &Vm| {
            vm.world
                .get_builtin_field(crate::program::BuiltinVar::DeltaTime, &ctx, &vm.program.info)
                .unwrap()
                .real()
        };

        // Fixed headless default at 30 FPS (~33.333 ms).
        let nominal = 1_000_000.0 / 30.0;
        assert!((read_dt(&vm) - nominal).abs() < 1e-6);

        // Simulated 100 ms pause passed from monotonic clock.
        vm.set_delta_time_us(100_000.0);
        assert!((read_dt(&vm) - 100_000.0).abs() < 1e-6);

        // Simulated 60 Hz frame interval (16.6665 ms).
        vm.set_delta_time_us(16_666.5);
        assert!((read_dt(&vm) - 16_666.5).abs() < 1e-6);

        // Reset restores fixed deterministic headless step.
        vm.reset_delta_time();
        assert!((read_dt(&vm) - nominal).abs() < 1e-6);
    }

    #[test]
    fn numeric_string_relational_compare_does_not_crash() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.strings = vec![Arc::from("5")];
        let sym = |name: &str| Symbol {
            name: Arc::from(name),
            scope: Some(-5),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![sym("gt"), sym("ge_false"), sym("ge_true"), sym("eq")];
        let ins = |opcode, first, second, immediate, comparison, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_s5 = || ins(Opcode::Push, Type::String, Type::Real, 0, 0, 0, None);
        let conv = |from, to| ins(Opcode::Conv, from, to, 0, 0, 0, None);
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, 0, None);
        let cmp = |kind: u8| {
            ins(
                Opcode::Compare,
                Type::Variable,
                Type::Variable,
                0,
                kind,
                0,
                None,
            )
        };
        let store_g = |sym_idx: usize| {
            ins(
                Opcode::Store,
                Type::Variable,
                Type::Bool,
                -5,
                0,
                0xa000_0000,
                Some(sym_idx),
            )
        };

        // gt = ("5" > 0), ge_false = (4 >= "5"), ge_true = (5 >= "5"), eq = ("5" == 5)
        vm.program.bodies.push(Body {
            instructions: vec![
                push_s5(),
                conv(Type::String, Type::Variable),
                push_i(0),
                conv(Type::Int, Type::Variable),
                cmp(6),
                store_g(0),
                push_i(4),
                conv(Type::Int, Type::Variable),
                push_s5(),
                conv(Type::String, Type::Variable),
                cmp(5),
                store_g(1),
                push_i(5),
                conv(Type::Int, Type::Variable),
                push_s5(),
                conv(Type::String, Type::Variable),
                cmp(5),
                store_g(2),
                push_s5(),
                conv(Type::String, Type::Variable),
                push_i(5),
                conv(Type::Int, Type::Variable),
                cmp(3),
                store_g(3),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("cmp_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        vm.execute(0, vec![]).unwrap();
        assert!(vm.globals.get("gt").unwrap().truth());
        assert!(!vm.globals.get("ge_false").unwrap().truth());
        assert!(vm.globals.get("ge_true").unwrap().truth());
        assert!(vm.globals.get("eq").unwrap().truth());
    }

    #[test]
    fn preserve_display_room_still_draws_solid_color_background_layer() {
        let mut vm = empty_test_vm();
        let mut bg_layer = Layer::empty(10, Arc::from("BGCOLOR"), 1000);
        bg_layer.data = LayerData::Background(crate::room_layers::Backdrop {
            element_id: ELEMENT_ID_BASE + 1,
            asset: -1,
            legacy: false,
            visible: true,
            tiled: [false, false],
            stretch: false,
            scale: [1.0, 1.0],
            tint: 0xff00_0000, // opaque black solid-color background
            frame: 0.0,
            speed: 0.0,
            per_step: false,
        });
        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_dark"),
            width: 32,
            height: 32,
            speed: 30,
            color: Color::BLACK,
            clear: false,
            preserve_display: true,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: vec![bg_layer],
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.program.info.width = 32;
        vm.program.info.height = 32;
        vm.start_game().unwrap();
        vm.tick().unwrap();

        // Paint a bright ghost pixel on the application surface and verify next tick's BGCOLOR layer clears it.
        vm.world
            .canvas
            .as_mut()
            .unwrap()
            .plot(10, 10, [255, 0, 255, 255]);
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(10, 10),
            [255, 0, 255, 255]
        );
        vm.tick().unwrap();
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(10, 10),
            [0, 0, 0, 255],
            "solid-color BGCOLOR layer must overwrite previous frame pixels even when preserve_display=true"
        );
    }

    #[test]
    fn draw_tile_respects_draw_set_alpha_and_color() {
        let mut vm = empty_test_vm();
        let mut tileset_img = Canvas::new(4, 2).unwrap();
        for y in 0..2 {
            for x in 2..4 {
                tileset_img.plot(x, y, [255, 255, 255, 255]);
            }
        }
        let tileset = vm
            .world
            .assets
            .graphics
            .add_test_tileset(tileset_img, [2, 2], 2, vec![0, 1]);
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(2)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
            .unwrap();
        vm.call_builtin("draw_clear_alpha", &ctx, vec![Value::Int(0), Value::Real(1.0)], 0)
            .unwrap();

        // alpha = 0 must leave destination untouched.
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_tile",
            &ctx,
            vec![
                Value::Int(tileset),
                Value::Int(1),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(0, 0),
            [0, 0, 0, 255]
        );

        // alpha = 0.5 with white blends halfway over black.
        vm.call_builtin("draw_set_color", &ctx, vec![Value::Int(0x00ff_ffff)], 0)
            .unwrap();
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.5)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_tile",
            &ctx,
            vec![
                Value::Int(tileset),
                Value::Int(1),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        let half = vm.world.surface(surf.id()).unwrap().pixel(0, 0);
        assert!(
            (126..=129).contains(&half[0])
                && (126..=129).contains(&half[1])
                && (126..=129).contains(&half[2]),
            "expected ~50% blended white tile, got {half:?}"
        );

        // alpha = 1.0 with BGR blue tint draws pure blue.
        vm.call_builtin("draw_set_color", &ctx, vec![Value::Int(0x00ff_0000)], 0)
            .unwrap();
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(1.0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_tile",
            &ctx,
            vec![
                Value::Int(tileset),
                Value::Int(1),
                Value::Int(0),
                Value::Real(2.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(2, 0),
            [0, 0, 255, 255]
        );
    }

    #[test]
    fn undefined_relational_compare_returns_false_without_error() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str| Symbol {
            name: Arc::from(name),
            scope: Some(-5),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("undef"),
            sym("lt"),
            sym("le"),
            sym("eq"),
            sym("ne"),
            sym("ge"),
            sym("gt"),
            sym("zero_gt_undef"),
            sym("undef_le_undef"),
            sym("undef_ge_undef"),
        ];
        let ins = |opcode, first, second, immediate, comparison, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_undef = || {
            ins(
                Opcode::PushGlobal,
                Type::Variable,
                Type::Real,
                -5,
                0,
                0xa000_0000,
                Some(0),
            )
        };
        let push_zero = || ins(Opcode::PushShort, Type::Short, Type::Real, 0, 0, 0, None);
        let conv = |from, to| ins(Opcode::Conv, from, to, 0, 0, 0, None);
        let cmp = |kind: u8| {
            ins(
                Opcode::Compare,
                Type::Variable,
                Type::Variable,
                0,
                kind,
                0,
                None,
            )
        };
        let store_g = |sym_idx: usize| {
            ins(
                Opcode::Store,
                Type::Variable,
                Type::Bool,
                -5,
                0,
                0xa000_0000,
                Some(sym_idx),
            )
        };

        let mut instructions = Vec::new();
        for (idx, kind) in [(1usize, 1u8), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)] {
            instructions.push(push_undef());
            instructions.push(push_zero());
            instructions.push(conv(Type::Int, Type::Variable));
            instructions.push(cmp(kind));
            instructions.push(store_g(idx));
        }
        // 0 > undefined -> false
        instructions.push(push_zero());
        instructions.push(conv(Type::Int, Type::Variable));
        instructions.push(push_undef());
        instructions.push(cmp(6));
        instructions.push(store_g(7));
        // undefined <= undefined -> true, undefined >= undefined -> true
        instructions.push(push_undef());
        instructions.push(push_undef());
        instructions.push(cmp(2));
        instructions.push(store_g(8));
        instructions.push(push_undef());
        instructions.push(push_undef());
        instructions.push(cmp(5));
        instructions.push(store_g(9));

        vm.program.bodies.push(Body { instructions });
        vm.program.codes.push(Code {
            name: Arc::from("undef_cmp_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        vm.globals.insert(Arc::from("undef"), Value::Undefined);
        vm.execute(0, vec![]).unwrap();

        assert!(!vm.globals.get("lt").unwrap().truth());
        assert!(!vm.globals.get("le").unwrap().truth());
        assert!(!vm.globals.get("eq").unwrap().truth());
        assert!(vm.globals.get("ne").unwrap().truth());
        assert!(!vm.globals.get("ge").unwrap().truth());
        assert!(!vm.globals.get("gt").unwrap().truth());
        assert!(!vm.globals.get("zero_gt_undef").unwrap().truth());
        assert!(vm.globals.get("undef_le_undef").unwrap().truth());
        assert!(vm.globals.get("undef_ge_undef").unwrap().truth());
    }

    #[test]
    fn equal_depth_instances_draw_newer_behind_older_in_gms2() {
        let mut vm = empty_test_vm();
        vm.program.info.version = [2022, 8, 0, 0];
        vm.program.info.width = 8;
        vm.program.info.height = 4;

        let make_spr = |vm: &mut Vm, rgba: [u8; 4]| {
            let mut c = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    c.plot(x, y, rgba);
                }
            }
            vm.world.assets.graphics.new_sprite(c, [0.0, 0.0]).unwrap()
        };
        let spr_green = make_spr(&mut vm, [0, 255, 0, 255]);
        let spr_red = make_spr(&mut vm, [255, 0, 0, 255]);
        let spr_blue = make_spr(&mut vm, [0, 0, 255, 255]);
        let spr_yellow = make_spr(&mut vm, [255, 255, 0, 255]);

        let make_spr_obj = |name: &str, sprite: i32| {
            let mut obj = make_object(name, None);
            obj.sprite = sprite;
            obj
        };
        vm.world.assets.objects = vec![
            make_spr_obj("obj_green", spr_green),
            make_spr_obj("obj_red", spr_red),
            make_spr_obj("obj_blue", spr_blue),
            make_spr_obj("obj_yellow", spr_yellow),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_depth_order"),
            width: 8,
            height: 4,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: Vec::new(),
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        // Case 1 (obj_ch2_scene8 vs px): older sets depth=100000, newer spawns and sets depth=100000.
        let older = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world
            .set_instance_field(older, InstField::Depth, Value::Real(100_000.0))
            .unwrap();
        let newer = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        vm.world
            .set_instance_field(newer, InstField::Depth, Value::Real(100_000.0))
            .unwrap();

        // Case 2 (dynamic depth move): a is created before b, then a moves onto b's depth later.
        let inst_a = vm.spawn(4.0, 0.0, 2, None, 0).unwrap();
        let inst_b = vm.spawn(4.0, 0.0, 3, None, 0).unwrap();
        vm.world
            .set_instance_field(inst_b, InstField::Depth, Value::Real(500.0))
            .unwrap();
        vm.world
            .set_instance_field(inst_a, InstField::Depth, Value::Real(500.0))
            .unwrap();

        vm.tick().unwrap();
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(1, 1),
            [0, 255, 0, 255],
            "older instance at same depth must draw on top of newer instance"
        );
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(5, 1),
            [255, 255, 0, 255],
            "instance moved onto depth later must draw behind instance already at that depth"
        );
    }

    #[test]
    fn same_depth_room_layers_draw_back_to_front() {
        use crate::room_layers::{Layer, LayerData, LayerSprite};

        let mut vm = empty_test_vm();
        vm.program.info.version = [2022, 8, 0, 0];
        vm.program.info.width = 4;
        vm.program.info.height = 4;

        let make_spr = |vm: &mut Vm, rgba: [u8; 4]| {
            let mut c = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    c.plot(x, y, rgba);
                }
            }
            vm.world.assets.graphics.new_sprite(c, [0.0, 0.0]).unwrap()
        };
        let top_spr = make_spr(&mut vm, [255, 0, 0, 255]);
        let back_spr = make_spr(&mut vm, [0, 0, 255, 255]);

        // Room layers are ordered front-to-back in GMS2: earlier layer (red) must draw ON TOP of
        // later layer (blue) when both have the exact same depth (e.g. Ch4 room_dw_church_ripplepuzzle_postgers).
        let mut front_layer = Layer::empty(10, Arc::from("Tiles_new_black"), 1_999_999);
        front_layer.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: 2_000_000,
                name: Arc::from("front"),
                sprite: top_spr,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                tint: 0xFFFF_FFFF,
                speed: 0.0,
                per_step: false,
                frame: 0.0,
                angle: 0.0,
            }],
        };
        let mut back_layer = Layer::empty(11, Arc::from("PARALLAX_1"), 1_999_999);
        back_layer.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: 2_000_001,
                name: Arc::from("back"),
                sprite: back_spr,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                tint: 0xFFFF_FFFF,
                speed: 0.0,
                per_step: false,
                frame: 0.0,
                angle: 0.0,
            }],
        };

        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_same_depth_layers"),
            width: 4,
            height: 4,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: vec![front_layer, back_layer],
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();
        vm.tick().unwrap();

        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(1, 1),
            [255, 0, 0, 255],
            "earlier room layer at same depth must draw on top of later layer"
        );
    }

    #[test]
    fn dynamic_depth_instance_draws_behind_room_layer_at_same_depth() {
        use crate::room_layers::{Layer, LayerData, LayerSprite};

        let mut vm = empty_test_vm();
        vm.program.info.version = [2022, 8, 0, 0];
        vm.program.info.width = 4;
        vm.program.info.height = 4;

        let make_spr = |vm: &mut Vm, rgba: [u8; 4]| {
            let mut c = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    c.plot(x, y, rgba);
                }
            }
            vm.world.assets.graphics.new_sprite(c, [0.0, 0.0]).unwrap()
        };
        let spr_beams = make_spr(&mut vm, [0, 128, 255, 255]);
        let spr_black = make_spr(&mut vm, [0, 0, 0, 255]);

        let mut marker_obj = make_object("obj_marker", None);
        marker_obj.sprite = spr_black;
        vm.world.assets.objects = vec![marker_obj];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let mut bg_sprites = Layer::empty(10, Arc::from("BG_Sprites"), 1_000_050);
        bg_sprites.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: 2_000_000,
                name: Arc::from("door_beams"),
                sprite: spr_beams,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                tint: 0xffff_ffff,
                speed: 0.0,
                per_step: true,
                frame: 0.0,
                angle: 0.0,
            }],
        };

        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_puzzlecloset_door"),
            width: 4,
            height: 4,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: vec![bg_sprites],
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        let marker = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world
            .set_instance_field(marker, InstField::Depth, Value::Real(1_000_050.0))
            .unwrap();

        vm.tick().unwrap();
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(1, 1),
            [0, 128, 255, 255],
            "BG_Sprites layer at depth 1000050 must draw on top of dynamic-depth marker at depth 1000050"
        );
    }

    #[test]
    fn object_selector_store_writes_to_all_matching_instances() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let mut child_obj = make_object("obj_astream_child", None);
        child_obj.parent = 0;
        vm.world.assets.objects = vec![
            make_object("obj_astream", None),
            child_obj,
            make_object("obj_other", None),
            make_object("obj_empty", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let id1 = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        let id2 = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        let id_child = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        let id_other = vm.spawn(0.0, 0.0, 2, None, 0).unwrap();

        let sym = |name: &str, scope: Option<i32>, inst_field: Option<InstField>| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("bstream", Some(0), None),
            sym("arr", Some(0), None),
            sym("alarm", Some(0), Some(InstField::Alarm)),
            sym("tag", Some(-3), None),
            sym("unused", Some(3), None),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, None);
        // obj_astream.bstream = 20;
        // obj_astream.arr[1] = 77;
        // obj_astream.alarm[3] = 14;
        // all.tag = 99;
        // obj_empty.unused = 1; (must be a no-op, not error)
        vm.program.bodies.push(Body {
            instructions: vec![
                push_i(20),
                ins(Opcode::Store, Type::Variable, Type::Int, 0, 0xa000_0000, Some(0)),
                push_i(77),
                push_i(0),
                push_i(1),
                ins(Opcode::Store, Type::Variable, Type::Int, 0, 0x0000_0000, Some(1)),
                push_i(14),
                push_i(0),
                push_i(3),
                ins(Opcode::Store, Type::Variable, Type::Int, 0, 0x0000_0000, Some(2)),
                push_i(99),
                ins(Opcode::Store, Type::Variable, Type::Int, -3, 0xa000_0000, Some(3)),
                push_i(1),
                ins(Opcode::Store, Type::Variable, Type::Int, 3, 0xa000_0000, Some(4)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("obj_store_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        vm.execute(0, vec![]).unwrap();

        for id in [id1, id2, id_child] {
            assert_eq!(
                vm.world.get_instance_var(id, "bstream").as_ref().map(Value::id),
                Some(20)
            );
            let arr = vm.world.get_instance_var(id, "arr").unwrap();
            assert_eq!(crate::vm::array_get(&arr, 1).unwrap().id(), 77);
            assert_eq!(vm.world.instances.get(&id).unwrap().get_alarm(3), 14);
            assert_eq!(
                vm.world.get_instance_var(id, "tag").as_ref().map(Value::id),
                Some(99)
            );
        }
        assert!(vm.world.get_instance_var(id_other, "bstream").is_none());
        assert!(vm.world.get_instance_var(id_other, "arr").is_none());
        assert_eq!(vm.world.instances.get(&id_other).unwrap().get_alarm(3), -1);
        assert_eq!(
            vm.world
                .get_instance_var(id_other, "tag")
                .as_ref()
                .map(Value::id),
            Some(99)
        );
    }

    #[test]
    fn parameter_string_uses_one_based_indices_for_launch_args() {
        let mut vm = empty_test_vm();
        vm.set_launch_args(vec![
            "launcher".to_string(),
            "switch_-1".to_string(),
            "returning_0".to_string(),
        ]);
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        assert_eq!(
            vm.call_builtin("parameter_count", &ctx, vec![], 0)
                .unwrap()
                .id(),
            3
        );
        let p = |vm: &mut Vm, i: i32| {
            vm.call_builtin("parameter_string", &ctx, vec![Value::Int(i)], 0)
                .unwrap()
                .to_string()
        };
        assert_eq!(p(&mut vm, 0), "test");
        assert_eq!(p(&mut vm, 1), "launcher");
        assert_eq!(p(&mut vm, 2), "switch_-1");
        assert_eq!(p(&mut vm, 3), "returning_0");
        assert_eq!(p(&mut vm, 4), "");
        assert_eq!(p(&mut vm, -1), "");
    }

    #[test]
    fn nested_array_pushac_promotes_scalar_and_oob_argument_index_is_undefined() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str, scope: Option<i32>, arg_kind| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("car_timer", Some(-5), ArgKind::None),
            sym("argument", Some(-15), ArgKind::Array),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, None);
        // global.car_timer = 0; global.car_timer[0][1] = 42; return argument[1];
        vm.program.bodies.push(Body {
            instructions: vec![
                push_i(0),
                ins(Opcode::Store, Type::Variable, Type::Int, -5, 0xa000_0000, Some(0)),
                push_i(42),
                ins(Opcode::Conv, Type::Int, Type::Variable, 0, 0, None),
                push_i(-5),
                push_i(0),
                ins(Opcode::Push, Type::Variable, Type::Real, 0, 0x9000_0000, Some(0)),
                push_i(1),
                ins(Opcode::Extended, Type::Short, Type::Real, -3, 0, None),
                push_i(-15),
                push_i(1),
                ins(Opcode::Push, Type::Variable, Type::Real, 0, 0x0000_0000, Some(1)),
                ins(Opcode::Return, Type::Variable, Type::Real, 0, 0, None),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("pushac_and_arg_oob"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        let ret = vm.execute(0, vec![Value::Int(7)]).unwrap();
        assert!(matches!(ret, Value::Undefined));
        let outer = vm.globals.get("car_timer").unwrap();
        let inner = crate::vm::array_get(outer, 0).unwrap();
        assert_eq!(crate::vm::array_get(&inner, 1).unwrap().id(), 42);
    }

    #[test]
    fn static_constructor_method_binds_dynamically_to_calling_struct() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.symbols = vec![Symbol {
            name: Arc::from("val"),
            scope: Some(-1),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        }];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Return, Type::Variable, Type::Real, 0, 0, None),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("static_getter"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        let ctx = Context::default();
        vm.reset_budget();
        let m = vm
            .bind_method(&Value::Function(0), Value::Int(-16), &ctx)
            .unwrap();
        let obj = std::rc::Rc::new(std::cell::RefCell::new(crate::value::StructData::default()));
        obj.borrow_mut().insert(Arc::from("val"), Value::Int(123));
        let out = vm
            .call_value(m, Value::Struct(obj), &ctx, vec![], 0)
            .unwrap();
        assert_eq!(out.id(), 123);
    }

    #[test]
    fn destroyed_instance_method_preserves_detached_scope_for_layer_scripts() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(make_object("obj_layershader", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.world.layers.push(Layer::empty(10, Arc::from("LAY"), 0));
        vm.world.canvas = Some(Canvas::new(16, 16).unwrap());

        let sym = |name: &str, scope: Option<i32>| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![sym("tag", Some(-1)), sym("seen", Some(-5))];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // global.seen = self.tag;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Store, Type::Variable, Type::Variable, -5, 0xa000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("layer_cb"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        let id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world
            .set_instance_var(id, Arc::from("tag"), Value::Int(777))
            .unwrap();
        let ctx = Context::instance(id);
        let m = vm
            .call_builtin("method", &ctx, vec![Value::Int(-1), Value::Function(0)], 0)
            .unwrap();
        vm.call_builtin("layer_script_begin", &ctx, vec![Value::Int(10), m], 0)
            .unwrap();
        vm.destroy_instance(id, false, 0).unwrap();
        vm.world.remove_destroyed();
        assert!(!vm.world.instances.contains_key(&id));

        // Also test invalid script id 0 on layer_script_end is skipped during draw.
        vm.call_builtin(
            "layer_script_end",
            &Context::default(),
            vec![Value::Int(10), Value::Int(0)],
            0,
        )
        .unwrap();
        vm.reset_budget();
        vm.draw_room_assets().unwrap();
        assert_eq!(vm.globals.get("seen").map(Value::id), Some(777));
    }

    #[test]
    fn negative_sprite_draws_and_missing_sprite_getters_do_not_crash() {
        let mut vm = empty_test_vm();
        let mut canvas = Canvas::new(16, 16).unwrap();
        let mut draw = crate::render_state::default_sprite_draw([0.0, 0.0]);
        draw.id = -4;
        vm.world.assets.graphics.draw(&mut canvas, &draw).unwrap();
        draw.id = -1;
        vm.world.assets.graphics.draw(&mut canvas, &draw).unwrap();

        let ctx = Context::default();
        assert_eq!(
            vm.call_builtin("sprite_get_name", &ctx, vec![Value::Int(-1)], 0)
                .unwrap()
                .to_string(),
            "<undefined>"
        );
        for builtin in [
            "sprite_get_width",
            "sprite_get_height",
            "sprite_get_xoffset",
            "sprite_get_yoffset",
            "sprite_get_number",
            "sprite_get_speed",
            "sprite_get_speed_type",
            "sprite_get_bbox_left",
            "sprite_get_bbox_top",
            "sprite_get_bbox_right",
            "sprite_get_bbox_bottom",
            "sprite_get_bbox_mode",
        ] {
            assert_eq!(
                vm.call_builtin(builtin, &ctx, vec![Value::Int(-1)], 0)
                    .unwrap()
                    .real(),
                0.0,
                "{builtin}(-1)"
            );
        }
    }

    #[test]
    fn instance_create_depth_and_layer_apply_var_struct_between_precreate_and_create() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str, scope: Option<i32>| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![sym("sides", Some(-1)), sym("seen_in_create", Some(-1))];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // PreCreate (code 0): self.sides = 4;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::PushShort, Type::Short, Type::Real, 4, 0, None),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(0)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("obj_precreate"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        // Create (code 1): self.seen_in_create = self.sides;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Store, Type::Variable, Type::Variable, -1, 0xa000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("obj_create"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 1,
            entry: 0,
            fast_locals: 0,
        });

        let mut obj = make_object("obj_shuriken", None);
        obj.events.insert((14, 0), vec![0]); // PreCreate
        obj.events.insert((0, 0), vec![1]); // Create
        vm.world.assets.objects.push(obj);
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.world
            .layers
            .push(Layer::empty(30, Arc::from("INST"), 0));

        let make_vars = |val: i32| {
            let mut data = crate::value::StructData::default();
            data.insert(Arc::from("sides"), Value::Int(val));
            data.insert(Arc::from("image_xscale"), Value::Real(2.5));
            Value::Struct(std::rc::Rc::new(std::cell::RefCell::new(data)))
        };

        let ctx = Context::default();
        vm.reset_budget();
        let id1 = vm
            .call_builtin(
                "instance_create_depth",
                &ctx,
                vec![
                    Value::Real(10.0),
                    Value::Real(20.0),
                    Value::Int(5),
                    Value::Int(0),
                    make_vars(0),
                ],
                0,
            )
            .unwrap()
            .id();
        assert_eq!(
            vm.world.get_instance_var(id1, "seen_in_create").map(|v| v.id()),
            Some(0)
        );
        assert_eq!(vm.world.instances.get(&id1).unwrap().image_xscale, 2.5);

        let id2 = vm
            .call_builtin(
                "instance_create_layer",
                &ctx,
                vec![
                    Value::Real(30.0),
                    Value::Real(40.0),
                    Value::Text(Arc::from("INST")),
                    Value::Int(0),
                    make_vars(7),
                ],
                0,
            )
            .unwrap()
            .id();
        assert_eq!(
            vm.world.get_instance_var(id2, "seen_in_create").map(|v| v.id()),
            Some(7)
        );
    }

    #[test]
    fn precise_bitmask_and_rotated_rect_collisions() {
        let mut vm = empty_test_vm();
        // Sprite 0: 75x75 hollow square frame (2px border, origin at 37,37) like spr_battlebg_0
        let box_canvas = Canvas::new(75, 75).unwrap();
        let spr_box = vm
            .world
            .assets
            .graphics
            .new_sprite(box_canvas, [37.0, 37.0])
            .unwrap();
        let stride = 75usize.div_ceil(8);
        let mut frame0_mask = vec![0u8; stride * 75];
        let mut frame1_mask = vec![0u8; stride * 75];
        for y in 0..75usize {
            for x in 0..75usize {
                let border = x < 2 || x >= 73 || y < 2 || y >= 73;
                let dst = if border { &mut frame0_mask } else { &mut frame1_mask };
                dst[y * stride + (x >> 3)] |= 1 << (7 - (x & 7));
            }
        }
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(spr_box, 1, vec![frame0_mask, frame1_mask]);

        // Sprite 1: 16x16 solid heart (origin 0,0, sep_masks = 0)
        let heart_canvas = Canvas::new(16, 16).unwrap();
        let spr_heart = vm
            .world
            .assets
            .graphics
            .new_sprite(heart_canvas, [0.0, 0.0])
            .unwrap();

        // Sprite 2: 40x8 rotated-rect bar (origin 20,4, sep_masks = 2)
        let bar_canvas = Canvas::new(40, 8).unwrap();
        let spr_bar = vm
            .world
            .assets
            .graphics
            .new_sprite(bar_canvas, [20.0, 4.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(spr_bar, 2, Vec::new());

        vm.world.assets.objects.push(make_object("obj_box", None));
        vm.world.assets.objects.push(make_object("obj_heart", None));
        vm.world.assets.objects.push(make_object("obj_bar", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Place hollow box at (320, 170) scaled 2x -> world [246, 396) x [96, 246),
        // walls at [246..250), [392..396), [96..100), [242..246).
        let box_id = vm.spawn(320.0, 170.0, 0, None, 0).unwrap();
        {
            let b = vm.world.instances.get_mut(&box_id).unwrap();
            b.sprite_index = spr_box;
            b.image_xscale = 2.0;
            b.image_yscale = 2.0;
            b.image_index = 0.0;
        }
        let heart_id = vm.spawn(312.0, 162.0, 1, None, 0).unwrap();
        vm.world.instances.get_mut(&heart_id).unwrap().sprite_index = spr_heart;

        // Heart in center of hollow box does NOT collide with border frame 0
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 162.0], 0, false), None);
        // Flush inside all 4 walls -> still free
        assert_eq!(vm.world.instance_collision(heart_id, [250.0, 162.0], 0, false), None);
        assert_eq!(vm.world.instance_collision(heart_id, [376.0, 162.0], 0, false), None);
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 100.0], 0, false), None);
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 226.0], 0, false), None);
        // Touching any of the 4 green walls (including sub-pixel 0.2px overlap!) -> collides
        assert_eq!(vm.world.instance_collision(heart_id, [249.8, 162.0], 0, false), Some(box_id));
        assert_eq!(vm.world.instance_collision(heart_id, [376.2, 162.0], 0, false), Some(box_id));
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 99.5], 0, false), Some(box_id));
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 226.5], 0, false), Some(box_id));

        // Switching box to frame 1 (filled interior mask) -> heart in center NOW collides
        vm.world.instances.get_mut(&box_id).unwrap().image_index = 1.0;
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 162.0], 0, false), Some(box_id));
        vm.world.instances.get_mut(&box_id).unwrap().image_index = 0.0;

        // Point & line shape collisions honor `precise`
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([320.0, 170.0]), 0, None, true),
            None
        );
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([320.0, 170.0]), 0, None, false),
            Some(box_id)
        );
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([247.0, 170.0]), 0, None, true),
            Some(box_id)
        );
        assert_eq!(
            vm.world.collision_shape(
                CollisionShape::Line([260.0, 170.0], [380.0, 170.0]),
                0,
                None,
                true
            ),
            None
        );
        assert_eq!(
            vm.world.collision_shape(
                CollisionShape::Line([240.0, 170.0], [260.0, 170.0]),
                0,
                None,
                true
            ),
            Some(box_id)
        );

        // Rotated rect (sep_masks = 2) at 45 degrees: corners of its AABB do NOT collide,
        // while points on the diagonal bar DO collide!
        let bar_id = vm.spawn(100.0, 100.0, 2, None, 0).unwrap();
        {
            let bar = vm.world.instances.get_mut(&bar_id).unwrap();
            bar.sprite_index = spr_bar;
            bar.image_angle = 45.0;
        }
        // Corner of AABB (around 86, 86) is empty space outside the 45-degree bar
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([86.0, 86.0]), 2, None, true),
            None
        );
        // Rotated Rectangle (sep_masks == 2) still tests OBB even with prec=false in GMS2
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([86.0, 86.0]), 2, None, false),
            None
        );
        // Center and point along rotated axis (+10, -10) ARE inside the bar
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([100.0, 100.0]), 2, None, true),
            Some(bar_id)
        );
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([110.0, 90.0]), 2, None, true),
            Some(bar_id)
        );
        // Heart near empty corner of rotated bar's AABB does NOT collide via SAT
        assert_eq!(vm.world.instance_collision(heart_id, [74.0, 74.0], 2, false), None);
        // Heart overlapping the rotated bar center DOES collide
        assert_eq!(
            vm.world.instance_collision(heart_id, [92.0, 92.0], 2, false),
            Some(bar_id)
        );
    }

    #[test]
    fn image_index_set_in_step_is_preserved_during_draw_then_advances() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, InstField, Symbol};

        let mut vm = empty_test_vm();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite_frames(
                vec![Canvas::new(8, 8).unwrap(), Canvas::new(8, 8).unwrap()],
                [0.0, 0.0],
            )
            .unwrap();
        let sym = |name: &str, inst_field: Option<InstField>| Symbol {
            name: Arc::from(name),
            scope: Some(-1),
            arg_kind: ArgKind::None,
            inst_field,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("image_index", Some(InstField::ImageIndex)),
            sym("seen_in_draw", None),
            sym("anim_ends", None),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // Code 0 (Step): self.image_index = 0;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::PushShort, Type::Short, Type::Real, 0, 0, None),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(0)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("step_reset_idx"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        // Code 1 (Draw): self.seen_in_draw = self.image_index;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Store, Type::Variable, Type::Variable, -1, 0xa000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("draw_record_idx"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 1,
            entry: 0,
            fast_locals: 0,
        });
        // Code 2 (Animation End): self.anim_ends = 1;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::PushShort, Type::Short, Type::Real, 1, 0, None),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(2)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("anim_end_flag"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 2,
            entry: 0,
            fast_locals: 0,
        });

        // Object 0: like obj_npc_doubter (Step pins image_index = 0 while image_speed = 0.2)
        let mut doubter = make_object("obj_doubter", None);
        doubter.sprite = spr;
        doubter.events.insert((3, 0), vec![0]); // Step
        doubter.events.insert((8, 0), vec![1]); // Draw
        // Object 1: normal animated sprite (2 frames, image_speed = 1.0)
        let mut anim = make_object("obj_anim", None);
        anim.sprite = spr;
        anim.events.insert((8, 0), vec![1]); // Draw
        anim.events.insert((7, 7), vec![2]); // Other -> Animation End
        vm.world.assets.objects.push(doubter);
        vm.world.assets.objects.push(anim);
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.program.info.width = 32;
        vm.program.info.height = 32;
        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_anim_test"),
            width: 32,
            height: 32,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: Vec::new(),
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        let doubter_id = vm.spawn(10.0, 10.0, 0, None, 0).unwrap();
        vm.world.instances.get_mut(&doubter_id).unwrap().image_speed = 0.2;
        let anim_id = vm.spawn(20.0, 20.0, 1, None, 0).unwrap();
        vm.world.instances.get_mut(&anim_id).unwrap().image_speed = 1.0;

        // Tick 0: both draw with image_index == 0.0, then advance after draw
        vm.tick().unwrap();
        assert_eq!(
            vm.world.get_instance_var(doubter_id, "seen_in_draw").map(|v| v.real()),
            Some(0.0)
        );
        assert!(
            (vm.world.instances.get(&doubter_id).unwrap().image_index - 0.2).abs() < 1e-6
        );
        assert_eq!(
            vm.world.get_instance_var(anim_id, "seen_in_draw").map(|v| v.real()),
            Some(0.0)
        );
        assert_eq!(vm.world.instances.get(&anim_id).unwrap().image_index, 1.0);
        assert!(vm.world.get_instance_var(anim_id, "anim_ends").is_none());

        // Tick 1: doubter STILL draws with 0.0; anim draws frame 1 then wraps and fires Animation End
        vm.tick().unwrap();
        assert_eq!(
            vm.world.get_instance_var(doubter_id, "seen_in_draw").map(|v| v.real()),
            Some(0.0)
        );
        assert_eq!(
            vm.world.get_instance_var(anim_id, "seen_in_draw").map(|v| v.real()),
            Some(1.0)
        );
        assert_eq!(vm.world.instances.get(&anim_id).unwrap().image_index, 0.0);
        assert_eq!(
            vm.world.get_instance_var(anim_id, "anim_ends").map(|v| v.id()),
            Some(1)
        );
    }

    #[test]
    fn centered_camera_fractional_target_and_defensive_builtins_do_not_crash() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(make_object("obj_player", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.program.info.width = 640;
        vm.program.info.height = 480;
        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_cam_test"),
            width: 640,
            height: 480,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: Vec::new(),
            views_enabled: true,
            views: vec![View {
                visible: true,
                x: 0,
                y: 0,
                width: 320,
                height: 240,
                port_x: 0,
                port_y: 0,
                port_width: 640,
                port_height: 480,
                border: [160, 120],
                speed: [-1, -1],
                target: 0,
            }],
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        // Exact fractional coordinate where (at - size) + border > at - border by 1 ULP
        // (reproduces Ch1 room_schoollobby Susie chalk run transition).
        let id = vm.spawn(449.0178542964169, 63.000258164455055, 0, None, 0).unwrap();
        vm.tick().unwrap();

        let ctx = Context::instance(id);
        // Deleted dynamic sprite draw & mutators must be safe no-ops (reproduces Ch2/Ch3 battle crash).
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap();
        let dyn_spr = vm
            .call_builtin(
                "sprite_create_from_surface",
                &ctx,
                vec![
                    surf.clone(),
                    Value::Int(0),
                    Value::Int(0),
                    Value::Int(8),
                    Value::Int(8),
                    Value::Bool(false),
                    Value::Bool(false),
                    Value::Int(0),
                    Value::Int(0),
                ],
                0,
            )
            .unwrap();
        assert!(dyn_spr.id() >= 0);
        vm.call_builtin("sprite_delete", &ctx, vec![dyn_spr.clone()], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![dyn_spr.clone(), Value::Int(0), Value::Int(0), Value::Int(0)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "sprite_set_offset",
            &ctx,
            vec![dyn_spr.clone(), Value::Int(1), Value::Int(1)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("sprite_duplicate", &ctx, vec![dyn_spr], 0)
                .unwrap()
                .id(),
            -1
        );

        // Zero-sized surface_create must clamp to 1x1 rather than erroring (Ch5 room_darkbulbTest).
        let zero_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(0), Value::Int(0)], 0)
            .unwrap();
        assert!(zero_surf.id() > 0);
        vm.call_builtin("surface_free", &ctx, vec![zero_surf], 0).unwrap();
        vm.call_builtin("surface_free", &ctx, vec![surf], 0).unwrap();

        // variable_instance_get/set on noone (-4) must safely no-op / return undefined.
        assert!(matches!(
            vm.call_builtin(
                "variable_instance_get",
                &ctx,
                vec![Value::Int(-4), Value::Text(Arc::from("x"))],
                0,
            )
            .unwrap(),
            Value::Undefined
        ));
        vm.call_builtin(
            "variable_instance_set",
            &ctx,
            vec![Value::Int(-4), Value::Text(Arc::from("x")), Value::Int(10)],
            0,
        )
        .unwrap();

        // ds_list_delete with -1 (from ds_list_find_index miss) must be a no-op (Ch4 organ battles).
        let list = vm.call_builtin("ds_list_create", &ctx, vec![], 0).unwrap();
        vm.call_builtin("ds_list_add", &ctx, vec![list.clone(), Value::Int(42)], 0)
            .unwrap();
        vm.call_builtin("ds_list_delete", &ctx, vec![list.clone(), Value::Int(-1)], 0)
            .unwrap();
        assert_eq!(
            vm.call_builtin("ds_list_size", &ctx, vec![list.clone()], 0)
                .unwrap()
                .id(),
            1
        );
        vm.call_builtin("ds_list_destroy", &ctx, vec![list], 0).unwrap();

        // array_delete with negative index counts from end.
        let arr = Value::array(vec![Value::Int(10), Value::Int(20), Value::Int(30)]);
        vm.call_builtin(
            "array_delete",
            &ctx,
            vec![arr.clone(), Value::Int(-1), Value::Int(1)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("array_length", &ctx, vec![arr], 0)
                .unwrap()
                .id(),
            2
        );
    }

    #[test]
    fn application_size_initialized_from_first_room_before_draw() {
        let mut vm = empty_test_vm();
        vm.world.assets.rooms = vec![
            Room {
                name: Arc::from("ROOM_INITIALIZE"),
                width: 640,
                height: 480,
                speed: 30,
                color: Color(0),
                clear: true,
                preserve_display: false,
                persistent: false,
                creation: None,
                placements: vec![],
                layers: vec![],
                views_enabled: false,
                views: vec![],
            },
            Room {
                name: Arc::from("room_intro"),
                width: 640,
                height: 320,
                speed: 30,
                color: Color(0),
                clear: true,
                preserve_display: false,
                persistent: false,
                creation: None,
                placements: vec![],
                layers: vec![],
                views_enabled: true,
                views: vec![View {
                    visible: true,
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 320,
                    port_x: 0,
                    port_y: 0,
                    port_width: 640,
                    port_height: 320,
                    border: [0, 0],
                    speed: [-1, -1],
                    target: -1,
                }],
            },
        ];
        // Enter first room (640x480), then immediately transition to a 640x320 room before
        // draw_frame() ever runs (Deltarune Ch3 boot pattern). Application surface must stay 640x480.
        vm.change_room(0).unwrap();
        assert_eq!(vm.world.render.application_size, Some((640, 480)));
        vm.change_room(1).unwrap();
        assert_eq!(vm.world.render.application_size, Some((640, 480)));
        vm.draw_frame().unwrap();
        assert_eq!(vm.frame().map(|f| f.dimensions()), Some((640, 480)));
    }

    #[test]
    fn negative_speed_friction_preserves_direction() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(Object {
            name: Arc::from("obj_spade"),
            sprite: -1,
            solid: false,
            visible: true,
            depth: 0,
            persistent: false,
            parent: -1,
            mask: -1,
            ancestors: vec![0],
            events: FxHashMap::default(),
            resolved_events: FxHashMap::default(),
            has_draw_event: false,
            collision_targets: vec![],
        });
        let ctx = Context::default();
        let id = vm.call_builtin("instance_create_depth", &ctx, vec![Value::Real(100.0), Value::Real(100.0), Value::Real(0.0), Value::Int(0)], 0).unwrap().id();
        vm.world.set_instance_field(id, InstField::Direction, Value::Real(270.0)).unwrap();
        vm.world.set_instance_field(id, InstField::Speed, Value::Real(-4.0)).unwrap();
        vm.world.set_instance_field(id, InstField::Friction, Value::Real(0.5)).unwrap();

        // Step motion 10 times until speed reaches 0: direction must remain 270.0!
        for _ in 0..10 {
            vm.tick().unwrap();
        }
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.direction - 270.0).abs() < 1e-6, "direction flipped to {}", inst.direction);
        assert_eq!(inst.speed, 0.0);
        assert!(inst.y < 100.0, "negative speed along 270 deg should move upward");

        // Now launch forward with positive speed: must move downward (y increasing).
        let y_before = inst.y;
        vm.world.set_instance_field(id, InstField::Speed, Value::Real(10.0)).unwrap();
        vm.world.set_instance_field(id, InstField::Friction, Value::Real(-1.0)).unwrap();
        vm.tick().unwrap();
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.direction - 270.0).abs() < 1e-6);
        assert!((inst.speed - 11.0).abs() < 1e-6);
        assert!(inst.y > y_before, "positive speed along 270 deg should move downward");
    }

    #[test]
    fn shared_save_root_across_chapters_and_legacy_fallback() {
        let base = std::env::temp_dir().join(format!("gmvm-saves-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ch1_dir = base.join("chapter1_windows");
        let ch2_dir = base.join("chapter2_windows");
        let shared_dir = base.join("shared_DELTARUNE");
        std::fs::create_dir_all(&ch1_dir).unwrap();
        std::fs::create_dir_all(&ch2_dir).unwrap();
        // Legacy save sitting next to Ch1 data.win
        std::fs::write(ch1_dir.join("legacy.ini"), "[G]\nName=KRIS\n").unwrap();

        let mut vm1 = empty_test_vm();
        vm1.program.info.name = Arc::from("DELTARUNE");
        vm1.program.info.display_name = Arc::from("DELTARUNE Chapter 1");
        vm1.set_game_directory(ch1_dir.clone());
        assert_eq!(vm1.save_namespace(), "DELTARUNE");
        vm1.set_save_directory(shared_dir.clone());

        let ctx = Context::default();
        // Legacy ini next to Ch1 data.win still reads via fallback!
        vm1.call_builtin("ini_open", &ctx, vec![Value::Text(Arc::from("legacy.ini"))], 0).unwrap();
        let legacy_name = vm1.call_builtin(
            "ini_read_string",
            &ctx,
            vec![Value::Text(Arc::from("G")), Value::Text(Arc::from("Name")), Value::Text(Arc::from(""))],
            0,
        ).unwrap();
        assert_eq!(legacy_name.to_string(), "KRIS");
        vm1.call_builtin("ini_close", &ctx, vec![], 0).unwrap();

        // Write a Ch1 save file -> lands in shared_dir
        let fh = vm1.call_builtin("file_text_open_write", &ctx, vec![Value::Text(Arc::from("filech1_0"))], 0).unwrap().id();
        assert!(fh >= 0);
        vm1.call_builtin("file_text_write_string", &ctx, vec![Value::Int(fh), Value::Text(Arc::from("KRIS_CH1_SAVE"))], 0).unwrap();
        vm1.call_builtin("file_text_close", &ctx, vec![Value::Int(fh)], 0).unwrap();
        assert!(shared_dir.join("filech1_0").is_file());

        // Now boot Chapter 2 in a completely different game directory, sharing shared_dir
        let mut vm2 = empty_test_vm();
        vm2.program.info.name = Arc::from("DELTARUNE");
        vm2.program.info.display_name = Arc::from("DELTARUNE Chapter 2");
        vm2.set_game_directory(ch2_dir.clone());
        assert_eq!(vm2.save_namespace(), "DELTARUNE");
        vm2.set_save_directory(shared_dir.clone());

        let exists = vm2.call_builtin("file_exists", &ctx, vec![Value::Text(Arc::from("filech1_0"))], 0).unwrap();
        assert!(exists.truth(), "Chapter 2 must see Chapter 1 save in shared save_root");
        let rh = vm2.call_builtin("file_text_open_read", &ctx, vec![Value::Text(Arc::from("filech1_0"))], 0).unwrap().id();
        assert!(rh >= 0);
        let content = vm2.call_builtin("file_text_read_string", &ctx, vec![Value::Int(rh)], 0).unwrap();
        assert_eq!(content.to_string(), "KRIS_CH1_SAVE");
        vm2.call_builtin("file_text_close", &ctx, vec![Value::Int(rh)], 0).unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }


    #[test]
    fn image_alpha_preserves_out_of_range_values() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(Object {
            name: Arc::from("obj_fadewhite"),
            sprite: -1,
            solid: false,
            visible: true,
            depth: 0,
            persistent: false,
            parent: -1,
            mask: -1,
            ancestors: vec![0],
            events: FxHashMap::default(),
            resolved_events: FxHashMap::default(),
            has_draw_event: false,
            collision_targets: vec![],
        });
        let ctx = Context::default();
        let id = vm.call_builtin(
            "instance_create_depth",
            &ctx,
            vec![Value::Real(0.0), Value::Real(0.0), Value::Real(-100.0), Value::Int(0)],
            0,
        ).unwrap().id();
        // GameMaker stores image_alpha unclamped; clamping happens only at render time.
        // DELTARUNE Jevil NEO (Final Chaos) relies on image_alpha = -0.3 -> >= 1.3 -> <= 0.0.
        vm.world.set_instance_field(id, InstField::ImageAlpha, Value::Real(-0.3)).unwrap();
        let v1 = vm.world.get_instance_field(id, InstField::ImageAlpha).unwrap().real();
        assert!((v1 - (-0.3)).abs() < 1e-9, "expected -0.3, got {v1}");
        vm.world.set_instance_field(id, InstField::ImageAlpha, Value::Real(1.35)).unwrap();
        let v2 = vm.world.get_instance_field(id, InstField::ImageAlpha).unwrap().real();
        assert!(v2 >= 1.3, "expected >= 1.3, got {v2}");
        // Render color clamping still keeps alpha in 0..=255.
        assert_eq!(Color(0x00ff_ffff).rgba(-0.3)[3], 0);
        assert_eq!(Color(0x00ff_ffff).rgba(1.35)[3], 255);
    }

    #[test]
    fn path_start_relative_and_smooth_curves() {
        let mut p = PathAsset {
            name: Arc::from("test_path"),
            smooth: false,
            closed: false,
            precision: 4,
            points: vec![[10.0, 20.0, 100.0], [110.0, 20.0, 100.0]],
        };
        assert!((p.length() - 100.0).abs() < 1e-6);
        // Relative transform: instance starts at (300, 400), path starts at (10, 20).
        let start = p.sample(0.0);
        let mid = PathAsset::transform_point(p.sample(0.5), start, [300.0, 400.0], 1.0, 0.0);
        assert!((mid[0] - 350.0).abs() < 1e-6 && (mid[1] - 400.0).abs() < 1e-6);
        let end = PathAsset::transform_point(p.sample(1.0), start, [300.0, 400.0], 1.0, 0.0);
        assert!((end[0] - 400.0).abs() < 1e-6 && (end[1] - 400.0).abs() < 1e-6);

        // Smooth curve should bend smoothly through midpoint instead of sharp corner at (100, 0).
        p.smooth = true;
        p.points = vec![[0.0, 0.0, 100.0], [100.0, 0.0, 100.0], [100.0, 100.0, 100.0]];
        let corner_sample = p.sample(0.5);
        assert!(
            corner_sample[0] < 95.0 && corner_sample[1] > 5.0,
            "expected smooth bend away from corner (100,0), got {:?}",
            corner_sample
        );
    }

    #[test]
    fn setowner_triggers_copy_on_write_for_shared_arrays() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.symbols = vec![
            Symbol {
                name: Arc::from("cached"),
                scope: Some(-5),
                arg_kind: ArgKind::None,
                inst_field: None,
                builtin_var: None,
                call_target: CallTarget::Builtin,
            },
            Symbol {
                name: Arc::from("local_copy"),
                scope: Some(-5),
                arg_kind: ArgKind::None,
                inst_field: None,
                builtin_var: None,
                call_target: CallTarget::Builtin,
            },
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, None);
        // Simulate: setowner(-5); global.local_copy[0] = 99;
        vm.program.bodies.push(Body {
            instructions: vec![
                push_i(99),
                push_i(-5),
                ins(Opcode::Extended, Type::Int, Type::Real, -5, 0, None),
                push_i(-5),
                push_i(0),
                ins(Opcode::Store, Type::Variable, Type::Int, -5, 0x0000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("cow_test"),
            locals: 0,
            arguments: 0,
            body: 0,
            offset: 0,
            byte_len: 0,
            entry: 0,
            fast_locals: 0,
        });

        let shared = Value::array(vec![Value::Int(10), Value::Int(20)]);
        vm.globals.insert(Arc::from("cached"), shared.clone());
        vm.globals.insert(Arc::from("local_copy"), shared);

        vm.execute(0, vec![]).unwrap();

        let cached_arr = match vm.globals.get("cached").unwrap() {
            Value::Array(a) => a.borrow().clone(),
            other => panic!("expected array, got {other:?}"),
        };
        let copy_arr = match vm.globals.get("local_copy").unwrap() {
            Value::Array(a) => a.borrow().clone(),
            other => panic!("expected array, got {other:?}"),
        };
        assert_eq!(cached_arr[0].integer(), 10, "shared cached array must not be mutated");
        assert_eq!(copy_arr[0].integer(), 99, "local_copy must have the updated element");
    }

    #[test]
    fn path_movement_updates_instance_direction() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_runner", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        // Horizontal path going left from (100, 50) to (0, 50)
        vm.world.assets.paths.push(Some(PathAsset {
            name: Arc::from("pth_left"),
            smooth: false,
            closed: false,
            precision: 4,
            points: vec![[100.0, 50.0, 100.0], [0.0, 50.0, 100.0]],
        }));
        let id = vm.spawn(100.0, 50.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.path_index = 0;
        inst.path_speed = 10.0;
        inst.path_position = 0.0;
        inst.path_scale = 1.0;
        inst.path_anchor = [0.0, 0.0];
        inst.path_origin = [0.0, 0.0];
        inst.direction = 0.0;

        vm.move_instances().unwrap();
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.x - 90.0).abs() < 1e-6);
        assert!(
            (inst.direction - 180.0).abs() < 1e-6,
            "expected direction 180.0 when moving left along path, got {}",
            inst.direction
        );
    }

    #[test]
    fn overlaps_ignores_subpixel_f32_room_scale_drift() {
        let mut vm = empty_test_vm();
        // 40x40 climbable wall tile (spr_climb_climbabletile: bbox 0..39, origin 0,0)
        let wall_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(40, 40).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(wall_spr, [0, 0, 39, 39])
            .unwrap();
        // Kris climb mask (spr_kris_climb_new_mask: bbox 5..24, 13..32, origin 15,23, scale 2 -> [-20..20])
        let kris_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(29, 42).unwrap(), [15.0, 23.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(kris_spr, [5, 13, 24, 32])
            .unwrap();

        vm.world.assets.objects = vec![
            make_object("obj_climb_climbable", None),
            make_object("obj_climb_kris", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let wall_id = vm.spawn(2440.0, 3360.0, 0, None, 0).unwrap();
        let wall = vm.world.instances.get_mut(&wall_id).unwrap();
        wall.sprite_index = wall_spr;
        wall.image_xscale = 8.0;
        // Actual f32 room-editor scale from room_dw_church_holywatercooler
        wall.image_yscale = f64::from(1.00000155_f32);

        let kris_id = vm.spawn(2660.0, 3380.0, 1, None, 0).unwrap();
        let kris = vm.world.instances.get_mut(&kris_id).unwrap();
        kris.sprite_index = kris_spr;
        kris.image_xscale = 2.0;
        kris.image_yscale = 2.0;

        let wall_inst = vm.world.instances.get(&wall_id).unwrap();
        let kris_inst = vm.world.instances.get(&kris_id).unwrap();
        // On the wall row (y=3380, bounds 3360..3400): must collide.
        assert!(vm.world.instances_collide(
            kris_inst,
            [2660.0, 3380.0],
            wall_inst,
            [2440.0, 3360.0]
        ));
        // One full tile below the wall (y=3420, bounds 3400..3440): must NOT collide despite 0.00006 px drift.
        assert!(!vm.world.instances_collide(
            kris_inst,
            [2660.0, 3420.0],
            wall_inst,
            [2440.0, 3360.0]
        ));
    }

    #[test]
    fn sprite_collision_bounds_clamped_to_sprite_dimensions() {
        let mut vm = empty_test_vm();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(19, 38).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(spr, [0, 25, 18, 38])
            .unwrap();
        vm.world.assets.objects = vec![make_object("obj_mainchara", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let id = vm.spawn(100.0, 200.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.sprite_index = spr;
        inst.image_xscale = 2.0;
        inst.image_yscale = 2.0;

        let rect = vm.world.bounds(id, [100.0, 200.0]).unwrap();
        assert_eq!(rect, [100.0, 250.0, 138.0, 276.0]);
        assert_eq!(
            vm.world.get_instance_field(id, InstField::BBoxBottom).unwrap().real(),
            275.0
        );

        // Intentionally extended manual bbox (bottom > height) must be preserved
        // so Queen's Mansion fire-painting switches remain reachable.
        let art = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(40, 60).unwrap(), [20.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(art, [0, 0, 39, 69])
            .unwrap();
        let art_id = vm.spawn(200.0, 560.0, 0, None, 0).unwrap();
        let art_inst = vm.world.instances.get_mut(&art_id).unwrap();
        art_inst.sprite_index = art;
        art_inst.image_xscale = 2.0;
        art_inst.image_yscale = 2.0;
        assert_eq!(
            vm.world.bounds(art_id, [200.0, 560.0]).unwrap(),
            [160.0, 560.0, 240.0, 700.0]
        );
    }

    #[test]
    fn fractional_image_speed_reaches_exact_integer_frame() {
        // Regression for DELTARUNE Ch4 Asgore flower pull (spr_asgore_flower_kneel, 4 frames):
        // image_speed = 0.15 for 20 ticks must land on frame 3.0, not 2.99999999999999911 (floor -> 2).
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_asgore_actor", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(56, 63).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_speed(spr, 1.0, true)
            .unwrap();
        if let Some(Some(s)) = vm.world.assets.graphics.sprites.get_mut(spr as usize) {
            s.frames = vec![1, 2, 3, 4];
        }
        let id = vm.spawn(365.0, 320.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&id).unwrap();
            inst.sprite_index = spr;
            inst.image_index = 0.0;
            inst.image_speed = 0.15;
        }
        for _ in 0..20 {
            vm.advance_animations().unwrap();
        }
        let idx = vm.world.instances.get(&id).unwrap().image_index;
        assert_eq!(
            idx.floor(),
            3.0,
            "expected frame 3 after 20 * 0.15_f32, got {idx}"
        );
        assert!(
            (idx - 3.0).abs() < 1e-5,
            "expected ~3.0 after 20 * 0.15_f32, got {idx}"
        );
    }

    #[test]
    fn roaring_knight_droop_up_stays_on_last_frame_with_f32_image_index() {
        // Regression for DELTARUNE Ch3 Roaring Knight cutscene (spr_roaringknight_droop_up, 6 frames):
        // image_speed = 0.2 for 30 ticks in GMS2 f32 accumulates to 5.9999986 (< 6.0 -> frame 5),
        // so it must NOT wrap back to hunched frame 0.
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_ch3_PTB02_roaringknight", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(64, 64).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_speed(spr, 1.0, true)
            .unwrap();
        if let Some(Some(s)) = vm.world.assets.graphics.sprites.get_mut(spr as usize) {
            s.frames = vec![1, 2, 3, 4, 5, 6];
        }
        let id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&id).unwrap();
            inst.sprite_index = spr;
            inst.image_index = 0.0;
            inst.image_speed = 0.2;
        }
        for _ in 0..30 {
            vm.advance_animations().unwrap();
        }
        let idx = vm.world.instances.get(&id).unwrap().image_index;
        assert_eq!(
            idx.floor(),
            5.0,
            "expected upright frame 5 after 30 * 0.2_f32 on 6-frame sprite, got {idx}"
        );
    }

    #[test]
    fn spriteless_instance_advances_image_index_by_image_speed() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_projector_footage", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let id = vm.spawn(240.0, 80.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.sprite_index = -1;
        inst.image_index = 0.0;
        inst.image_speed = 0.25;

        vm.advance_animations().unwrap();
        vm.advance_animations().unwrap();
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.image_index - 0.5).abs() < 1e-9);
    }

    #[test]
    fn zero_image_speed_wraps_manual_image_index_like_gms2() {
        // Regression for DELTARUNE Ch3 Pippins dice (obj_bullet_dice):
        // image_speed == 0, Draw_0 manually does `image_index += 1` and Alarm_1
        // computes `pips = floor(image_index) / 4`. GMS2 wraps image_index into
        // [0, image_number) every frame even when image_speed == 0.
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_bullet_dice", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(32, 32).unwrap(), [16.0, 16.0])
            .unwrap();
        if let Some(Some(s)) = vm.world.assets.graphics.sprites.get_mut(spr as usize) {
            s.frames = vec![0; 12];
        }

        let id = vm.spawn(100.0, 100.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&id).unwrap();
            inst.sprite_index = spr;
            inst.image_speed = 0.0;
            inst.image_index = 12.0;
        }
        vm.advance_animations().unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().image_index, 0.0);

        vm.world.instances.get_mut(&id).unwrap().image_index = 16.0;
        vm.advance_animations().unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().image_index, 4.0);

        vm.world.instances.get_mut(&id).unwrap().image_index = -1.0;
        vm.advance_animations().unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().image_index, 11.0);
    }

    #[test]
    fn rotated_rect_mask_uses_obb_against_precise_heart() {
        let mut vm = empty_test_vm();
        // Diagonal laser with Rectangle mask (sep_masks == 0), matching spr_lasergun_laser.
        let laser_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(39, 13).unwrap(), [0.0, 6.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(laser_spr, [6, 5, 35, 7])
            .unwrap();

        // Precise heart mask (sep_masks == 1), matching spr_dodgeheartmask.
        let heart_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(20, 20).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(heart_spr, [2, 2, 17, 17])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(heart_spr, 1, vec![vec![0xff; 3 * 20]]);

        vm.world.assets.objects = vec![
            make_object("obj_queen_laser", None),
            make_object("obj_heart", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let laser_id = vm.spawn(300.0, 100.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&laser_id).unwrap();
            inst.sprite_index = laser_spr;
            inst.image_xscale = 10.0;
            inst.image_yscale = 1.0;
            inst.image_angle = 315.0; // Diagonal down-right
        }
        let heart_id = vm.spawn(420.0, 110.0, 1, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&heart_id).unwrap();
            inst.sprite_index = heart_spr;
        }

        // Heart at (420, 110) is well inside the laser's AABB [340..560, 100..360]
        // but far away from the thin diagonal beam (y = 100 + (x - 300) -> y = 220 at x = 420).
        let laser = vm.world.instances.get(&laser_id).unwrap();
        let heart = vm.world.instances.get(&heart_id).unwrap();
        assert!(
            !vm.world
                .instances_collide(laser, [laser.x, laser.y], heart, [420.0, 110.0]),
            "empty corner of diagonal laser AABB must not hit precise heart"
        );
        // Heart directly on the diagonal beam (x = 420, y = 210) MUST collide.
        assert!(
            vm.world
                .instances_collide(laser, [laser.x, laser.y], heart, [420.0, 210.0]),
            "diagonal laser beam must hit precise heart on the beam"
        );
    }

    #[test]
    fn rotated_rectangle_mask_uses_obb_even_when_prec_false() {
        let mut vm = empty_test_vm();
        // Matches spr_doorAny in DELTARUNE Ch3 (40x40, sep_masks == 2 / Rotated Rectangle).
        let door_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(40, 40).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(door_spr, [0, 0, 39, 39])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(door_spr, 2, Vec::new());

        vm.world.assets.objects = vec![make_object("obj_doorAny", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Exact room_dw_puzzlecloset_0 exit door placement: (191, 274), scale (1, 4), angle -45.
        let door_id = vm.spawn(191.0, 274.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&door_id).unwrap();
            inst.sprite_index = door_spr;
            inst.image_xscale = 1.0;
            inst.image_yscale = 4.0;
            inst.image_angle = -45.0;
        }

        // Kris's spawn bbox at (200, 298) with scale (2, 2) and spr_krisd bbox [0, 25, 18, 38]
        // -> [200, 348, 237, 375]. Inside the door's AABB [77.9, 274, 219.3, 415.4],
        // but outside the -45 deg rotated rectangle (right edge at y=348 is x ~ 173.6).
        let spawn_rect = CollisionShape::Rect([200.0, 348.0, 237.0, 375.0]);
        assert_eq!(
            vm.world.collision_shape(spawn_rect, 0, None, false),
            None,
            "prec=false must still test OBB for Rotated Rectangle (sep_masks == 2) masks"
        );

        // Walking left into the actual angled door strip (x = 140..170, y = 348..375) MUST hit.
        let inside_door = CollisionShape::Rect([140.0, 348.0, 170.0, 375.0]);
        assert_eq!(
            vm.world.collision_shape(inside_door, 0, None, false),
            Some(door_id),
            "walking into the rotated door strip must still trigger collision"
        );
    }

    #[test]
    fn draw_sprite_and_part_respect_draw_set_alpha() {
        let mut vm = empty_test_vm();
        let mut img = Canvas::new(4, 4).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                img.plot(x, y, [255, 255, 255, 255]);
            }
        }
        let spr = vm.world.assets.graphics.new_sprite(img, [0.0, 0.0]).unwrap();
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(4)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
            .unwrap();
        vm.call_builtin("draw_clear_alpha", &ctx, vec![Value::Int(0), Value::Real(1.0)], 0)
            .unwrap();

        // draw_sprite_part with draw_set_alpha(0.5) must blend at 50% (fixes obj_legend_neo fire).
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.5)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite_part",
            &ctx,
            vec![
                Value::Int(spr),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(4.0),
                Value::Real(4.0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        let part_px = vm.world.surface(surf.id()).unwrap().pixel(0, 0);
        assert!(
            (126..=129).contains(&part_px[0])
                && (126..=129).contains(&part_px[1])
                && (126..=129).contains(&part_px[2]),
            "expected ~50% blended draw_sprite_part, got {part_px:?}"
        );

        // draw_sprite with draw_set_alpha(0.0) must leave destination untouched.
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![Value::Int(spr), Value::Int(0), Value::Real(4.0), Value::Real(0.0)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(4, 0),
            [0, 0, 0, 255]
        );
    }

    #[test]
    fn surface_copy_resets_full_raster_state() {
        let mut vm = empty_test_vm();
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let src_s = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap();
        let dst_s = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap();
        // Fill src_s with opaque cyan [40, 200, 220, 255]
        vm.world
            .surface_mut(src_s.id())
            .unwrap()
            .clear(Color(0x00DCC828), 1.0);
        // Fill dst_s with semi-transparent red
        vm.world
            .surface_mut(dst_s.id())
            .unwrap()
            .clear(Color(0x00140AFA), 0.4);

        // Set adversarial raster state: alpha-only mask, alpha_test, bm_dest_alpha
        vm.world.render.raster.blend = true;
        vm.world.render.raster.color_mask = [false, false, false, true];
        vm.world.render.raster.alpha_test = true;
        vm.world.render.raster.alpha_ref = 200;
        vm.world.render.raster.factors = [7, 8, 7, 8];
        let saved = vm.world.render.raster;

        vm.call_builtin(
            "surface_copy",
            &ctx,
            vec![dst_s.clone(), Value::Real(0.0), Value::Real(0.0), src_s.clone()],
            0,
        )
        .unwrap();
        assert_eq!(vm.world.surface(dst_s.id()).unwrap().pixel(2, 2), [40, 200, 220, 255]);
        assert!(vm.world.render.raster == saved);

        // Also test surface_copy_part with the same adversarial raster state
        vm.world
            .surface_mut(dst_s.id())
            .unwrap()
            .clear(Color(0x001E140A), 0.2);
        let dst_bg = vm.world.surface(dst_s.id()).unwrap().pixel(0, 0);
        vm.call_builtin(
            "surface_copy_part",
            &ctx,
            vec![
                dst_s.clone(),
                Value::Real(2.0),
                Value::Real(2.0),
                src_s,
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(4.0),
                Value::Real(4.0),
            ],
            0,
        )
        .unwrap();
        assert_eq!(vm.world.surface(dst_s.id()).unwrap().pixel(3, 3), [40, 200, 220, 255]);
        assert_eq!(vm.world.surface(dst_s.id()).unwrap().pixel(0, 0), dst_bg);
        assert!(vm.world.render.raster == saved);
    }

    #[test]
    fn with_select_iterates_newest_to_oldest_while_world_select_stays_oldest_first() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(make_object("obj_actor", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let first = vm.spawn(84.0, 177.0, 0, None, 0).unwrap();
        let second = vm.spawn(294.0, 196.0, 0, None, 0).unwrap();
        assert_eq!(vm.world.select(0), vec![first, second]);

        let ctx = Context {
            this: Receiver::Global,
            other: Receiver::Global,
            event: None,
        };
        let with_ids: Vec<i32> = vm
            .select(&Value::Int(0), &ctx)
            .into_iter()
            .filter_map(|r| match r {
                Receiver::Instance(id) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(with_ids, vec![second, first]);
    }

    #[test]
    fn unindexed_alarm_reads_and_writes_slot_zero() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_incense_bullet", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.program.symbols = vec![Symbol {
            name: Arc::from("alarm"),
            scope: Some(-1),
            arg_kind: ArgKind::None,
            inst_field: Some(InstField::Alarm),
            builtin_var: None,
            call_target: CallTarget::Builtin,
        }];
        let ins = |opcode, first, second, immediate, operand, symbol, comparison| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // Mirrors Ch4 `obj_incense_bullet_Collision_obj_incense_cloud`:
        //   if (alarm < 0) { alarm = 1; }
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0), 0),
                ins(Opcode::PushShort, Type::Short, Type::Real, 0, 0, None, 0),
                ins(Opcode::Compare, Type::Int, Type::Variable, 256, 0, None, 1),
                ins(Opcode::BranchFalse, Type::Real, Type::Real, 0, 0, None, 0),
                ins(Opcode::PushShort, Type::Short, Type::Real, 1, 0, None, 0),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(0), 0),
            ],
        });
        vm.program.bodies[0].instructions[3].target = Some(6);
        vm.program.codes.push(Code {
            name: Arc::from("unindexed_alarm_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        vm.reset_budget();
        vm.run_code(0, Context::instance(id), vec![], 0).unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().get_alarm(0), 1);
    }

    #[test]
    fn mask_index_negative_falls_back_to_sprite_index() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_bramble", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let canvas = crate::graphics::Canvas::new(16, 16).unwrap();
        let spr = vm.world.assets.graphics.new_sprite(canvas, [0.0, 0.0]).unwrap();
        let id = vm.spawn(10.0, 20.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.sprite_index = spr;
        inst.mask_index = -1;
        let inst_ref = vm.world.instances.get(&id).unwrap();
        assert_eq!(vm.world.instance_sprite(inst_ref).unwrap().size, [16, 16]);
        // GameMaker treats mask_index = noone (-4) identically to -1:
        // fall back to sprite_index (e.g. DELTARUNE Ch5 obj_bramble Alarm_1).
        vm.world.instances.get_mut(&id).unwrap().mask_index = -4;
        let inst_ref = vm.world.instances.get(&id).unwrap();
        assert_eq!(vm.world.instance_sprite(inst_ref).unwrap().size, [16, 16]);
    }

    #[test]
    fn draw_surface_tiled_ext_matches_gm_rb_channel_order() {
        let mut vm = empty_test_vm();
        vm.world.canvas = Some(crate::graphics::Canvas::new(16, 16).unwrap());
        let ctx = Context::instance(0);
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap()
            .id();
        // Fill surface with pink leaf sprite color RGB(255, 141, 255) = BGR 0xff8dff.
        vm.call_builtin("surface_set_target", &ctx, vec![Value::Int(surf)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_clear_alpha",
            &ctx,
            vec![Value::Int(0x00ff_8dff), Value::Real(1.0)],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();

        // Draw tiled with obj_leafpetals image_blend 0x327f4c:
        // R/B swap yields blend RGB(50, 127, 76) -> pink * blend = RGB(50, 70, 76).
        vm.call_builtin(
            "draw_surface_tiled_ext",
            &ctx,
            vec![
                Value::Int(surf),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(1.0),
                Value::Real(1.0),
                Value::Int(0x0032_7f4c),
                Value::Real(1.0),
            ],
            0,
        )
        .unwrap();
        let px = vm.world.canvas.as_ref().unwrap().pixel(4, 4);
        assert_eq!(px, [50, 70, 76, 255]);
    }

    #[test]
    fn destroyed_instance_compares_equal_to_noone_and_exits_with_loop() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![
            make_object("obj_ufohat", None),
            make_object("obj_bullet", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let owner = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        let bullet0 = vm.spawn(10.0, 10.0, 1, None, 0).unwrap();
        let bullet1 = vm.spawn(20.0, 20.0, 1, None, 0).unwrap();

        vm.world
            .instances
            .get_mut(&bullet0)
            .unwrap()
            .vars
            .insert(Arc::from("previous_bullet"), Value::Int(-4));
        vm.world
            .instances
            .get_mut(&bullet1)
            .unwrap()
            .vars
            .insert(Arc::from("previous_bullet"), Value::Int(bullet0));
        vm.world
            .instances
            .get_mut(&owner)
            .unwrap()
            .vars
            .insert(Arc::from("last_bullet"), Value::Int(bullet1));
        vm.world
            .instances
            .get_mut(&owner)
            .unwrap()
            .vars
            .insert(Arc::from("visited"), Value::Int(0));

        // Live instance does not compare equal to noone (-4).
        assert!(!vm.is_destroyed_instance_vs_noone(&Value::Int(bullet0), &Value::Int(-4)));
        // Arbitrary never-created integer >= INSTANCE_BASE does not compare equal to noone.
        assert!(!vm.is_destroyed_instance_vs_noone(&Value::Int(bullet1 + 999), &Value::Int(-4)));

        // Destroy bullet0 while bullet1 still points to it (exact DELTARUNE Ch5 ufohat_Draw_0 scenario).
        vm.destroy_instance(bullet0, false, 0).unwrap();
        assert!(vm.world.is_destroyed_instance(bullet0));
        assert!(vm.is_destroyed_instance_vs_noone(&Value::Int(bullet0), &Value::Int(-4)));
        assert!(vm.is_destroyed_instance_vs_noone(&Value::Int(-4), &Value::Int(bullet0)));

        let sym = |name: &str, scope: i32| Symbol {
            name: Arc::from(name),
            scope: Some(scope),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("last_bullet", -1),
            sym("lb", -7),
            sym("previous_bullet", -1),
            sym("visited", -2),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol, comparison| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };

        // Mirrors DELTARUNE Ch5 `obj_plat_enm_yellow_ufohat_Draw_0`:
        //   var lb = last_bullet;
        //   while (lb != noone) {
        //       with (lb) {
        //           other.visited += 1;
        //           lb = previous_bullet;
        //       }
        //   }
        let mut instructions = vec![
            // 0: lb = self.last_bullet
            ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0), 0),
            ins(Opcode::Store, Type::Variable, Type::Variable, -7, 0xa000_0000, Some(1), 0),
            // 2: loop_head: lb != -4
            ins(Opcode::PushLocal, Type::Variable, Type::Real, -7, 0xa000_0000, Some(1), 0),
            ins(Opcode::PushShort, Type::Short, Type::Real, -4, 0, None, 0),
            ins(Opcode::Compare, Type::Int, Type::Variable, 0, 0, None, 4),
            ins(Opcode::BranchFalse, Type::Real, Type::Real, 0, 0, None, 0), // 5 -> 16 (exit)
            // 6: with (lb)
            ins(Opcode::PushLocal, Type::Variable, Type::Real, -7, 0xa000_0000, Some(1), 0),
            ins(Opcode::Conv, Type::Variable, Type::Int, 0, 0, None, 0),
            ins(Opcode::WithEnter, Type::Real, Type::Real, 0, 0, None, 0),   // 8 -> 16 (after with)
            // 9: other.visited = other.visited + 1
            ins(Opcode::Push, Type::Variable, Type::Real, -2, 0xa000_0000, Some(3), 0),
            ins(Opcode::PushShort, Type::Short, Type::Real, 1, 0, None, 0),
            ins(Opcode::Add, Type::Int, Type::Variable, 0, 0, None, 0),
            ins(Opcode::Store, Type::Variable, Type::Variable, -2, 0xa000_0000, Some(3), 0),
            // 13: lb = self.previous_bullet
            ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(2), 0),
            ins(Opcode::Store, Type::Variable, Type::Variable, -7, 0xa000_0000, Some(1), 0),
            // 15: WithNext -> 9; 16: Branch -> 2
            ins(Opcode::WithNext, Type::Real, Type::Real, 0, 0, None, 0),    // 15 -> 9
            ins(Opcode::Branch, Type::Real, Type::Real, 0, 0, None, 0),      // 16 -> 2
            // 17: Exit
            ins(Opcode::Exit, Type::Real, Type::Real, 0, 0, None, 0),
        ];
        instructions[5].target = Some(17);
        instructions[8].target = Some(16);
        instructions[15].target = Some(9);
        instructions[16].target = Some(2);

        vm.program.bodies.push(Body { instructions });
        vm.program.codes.push(Code {
            name: Arc::from("ufohat_draw_loop_test"),
            locals: 1,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        vm.reset_budget();
        vm.run_code(0, Context::instance(owner), vec![], 0).unwrap();
        assert_eq!(
            vm.world
                .instances
                .get(&owner)
                .unwrap()
                .vars
                .get("visited")
                .unwrap()
                .integer(),
            1
        );
    }
}
