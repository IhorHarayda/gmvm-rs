#[derive(Clone, Copy)]
pub(super) enum ColliderKind<'a> {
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
pub(super) struct Collider<'a> {
    pub(super) aabb: [f64; 4],
    pub(super) kind: ColliderKind<'a>,
}

impl Collider<'_> {
    #[inline]
    pub(super) fn contains_point(&self, [wx, wy]: [f64; 2]) -> bool {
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
    pub(super) fn min_precise_scale(&self) -> f64 {
        match self.kind {
            ColliderKind::Precise { min_abs_scale, .. } => min_abs_scale,
            _ => 1.0,
        }
    }

    pub(super) fn intersects(&self, other: &Self) -> bool {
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
            | (
                ColliderKind::Obb {
                    rect_mask: true, ..
                },
                ColliderKind::Aabb,
            )
            | (
                ColliderKind::Aabb,
                ColliderKind::Obb {
                    rect_mask: true, ..
                },
            )
            | (
                ColliderKind::Obb {
                    rect_mask: true, ..
                },
                ColliderKind::Obb {
                    rect_mask: true, ..
                },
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
pub(super) fn rect_corners(r: [f64; 4]) -> [[f64; 2]; 4] {
    [[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
}

pub(super) fn sat_quads_overlap(a: [[f64; 2]; 4], b: [[f64; 2]; 4]) -> bool {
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
pub(super) fn sample_rect_any(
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

pub(super) fn point_segment_dist_sq(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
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
    pub(super) fn contains_point(self, [px, py]: [f64; 2]) -> bool {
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

    pub(super) fn intersects_collider(self, collider: &Collider<'_>, precise: bool) -> bool {
        if !self.intersects_rect(collider.aabb) {
            return false;
        }
        // GameMaker's `prec = false` only skips pixel-precise masks (`sep_masks == 1`)
        // and axis-aligned rectangle masks (`sep_masks == 0`); sprites with a
        // Rotated Rectangle collision mask (`sep_masks == 2`, `rect_mask == false`)
        // always collide using their oriented bounding box (e.g. angled `obj_doorAny`
        // in `room_dw_puzzlecloset_0`/`3` checked by `obj_mainchara` with `prec = false`).
        if matches!(collider.kind, ColliderKind::Aabb)
            || (!precise
                && !matches!(
                    collider.kind,
                    ColliderKind::Obb {
                        rect_mask: false,
                        ..
                    }
                ))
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

pub(super) fn line_clip_rect(p0: [f64; 2], p1: [f64; 2], r: [f64; 4]) -> Option<(f64, f64)> {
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

pub(super) fn line_intersects_rect(p0: [f64; 2], p1: [f64; 2], r: [f64; 4]) -> bool {
    line_clip_rect(p0, p1, r).is_some()
}

/// Sub-pixel tolerance for AABB overlap tests. GameMaker's room editor often
/// serializes integer tile scales with tiny `f32` drift (e.g. `1.00000155` or
/// `3.00000143` on 40x40 `obj_climb_climbable` instances in DELTARUNE Ch4),
/// which would otherwise extend `bbox_bottom` by ~0.00006–0.00016 px and cause
/// `place_meeting` to falsely collide one full tile outside the wall.
pub(super) const COLLISION_EPSILON: f64 = 1e-3;

#[inline(always)]
pub(crate) fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] + COLLISION_EPSILON < b[2]
        && a[2] > b[0] + COLLISION_EPSILON
        && a[1] + COLLISION_EPSILON < b[3]
        && a[3] > b[1] + COLLISION_EPSILON
}
