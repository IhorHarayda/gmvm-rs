use super::*;

pub(crate) struct Random {
    state: [u32; 16],
    index: usize,
    pub(super) seed: u32,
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
    pub(super) fn reseed(&mut self, seed: u32) {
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

pub(super) fn raster_arguments<const N: usize>(args: &[Value]) -> [Value; N] {
    if let [Value::Array(values)] = args {
        let values = values.borrow();
        std::array::from_fn(|i| values.get(i).cloned().unwrap_or(Value::Undefined))
    } else {
        std::array::from_fn(|i| args.get(i).cloned().unwrap_or(Value::Undefined))
    }
}

pub(super) fn format_string(template: &str, args: &Value) -> Result<String> {
    let Value::Array(args) = args else {
        return Err(Error::new("format arguments must be an array"));
    };
    let mut text = template.to_string();
    for (i, value) in args.borrow().iter().enumerate() {
        text = text.replace(&format!("{{{i}}}"), &value.to_string());
    }
    Ok(text)
}

pub(super) const IDENTITY: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

pub(super) fn array_matrix(value: &Value) -> Result<[f64; 16]> {
    let Value::Array(array) = value else {
        return Err(Error::new("expected matrix array"));
    };
    let array = array.borrow();
    if array.len() != 16 {
        return Err(Error::new("matrix must have 16 elements"));
    }
    Ok(std::array::from_fn(|index| array[index].real()))
}

pub(super) fn merge_rgb(a: i32, b: i32, amount: f64) -> i32 {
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

pub(super) fn mul_matrix(left: [f64; 16], right: [f64; 16]) -> [f64; 16] {
    std::array::from_fn(|i| {
        (0..4)
            .map(|j| left[(i / 4) * 4 + j] * right[j * 4 + i % 4])
            .sum()
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_lookat_9(
    fx: f64,
    fy: f64,
    fz: f64,
    tx: f64,
    ty: f64,
    tz: f64,
    ux: f64,
    uy: f64,
    uz: f64,
) -> [f64; 16] {
    build_lookat([fx, fy, fz], [tx, ty, tz], [ux, uy, uz])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_trs_9(
    tx: f64,
    ty: f64,
    tz: f64,
    rx: f64,
    ry: f64,
    rz: f64,
    sx: f64,
    sy: f64,
    sz: f64,
) -> [f64; 16] {
    build_matrix([tx, ty, tz], [rx, ry, rz], [sx, sy, sz])
}

pub(super) fn build_ortho_matrix(w: f64, h: f64, zn: f64, zf: f64) -> [f64; 16] {
    let dz = (zf - zn).max(f64::EPSILON);
    [
        2.0 / w.max(f64::EPSILON),
        0.0,
        0.0,
        0.0,
        0.0,
        2.0 / h.max(f64::EPSILON),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0 / dz,
        0.0,
        0.0,
        0.0,
        -zn / dz,
        1.0,
    ]
}

pub(super) fn build_perspective_fov_matrix(fov: f64, aspect: f64, zn: f64, zf: f64) -> [f64; 16] {
    let ys = 1.0 / (fov.to_radians() * 0.5).tan().max(f64::EPSILON);
    let xs = ys / aspect.max(f64::EPSILON);
    let dz = (zf - zn).max(f64::EPSILON);
    [
        xs,
        0.0,
        0.0,
        0.0,
        0.0,
        ys,
        0.0,
        0.0,
        0.0,
        0.0,
        zf / dz,
        1.0,
        0.0,
        0.0,
        -zn * zf / dz,
        0.0,
    ]
}

pub(super) fn build_matrix(pos: [f64; 3], rot: [f64; 3], scale: [f64; 3]) -> [f64; 16] {
    let (sx, cx) = rot[0].to_radians().sin_cos();
    let (sy, cy) = rot[1].to_radians().sin_cos();
    let (sz, cz) = rot[2].to_radians().sin_cos();
    let rx = [
        1.0, 0.0, 0.0, 0.0, 0.0, cx, -sx, 0.0, 0.0, sx, cx, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let ry = [
        cy, 0.0, sy, 0.0, 0.0, 1.0, 0.0, 0.0, -sy, 0.0, cy, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let rz = [
        cz, -sz, 0.0, 0.0, sz, cz, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let sc = [
        scale[0], 0.0, 0.0, 0.0, 0.0, scale[1], 0.0, 0.0, 0.0, 0.0, scale[2], 0.0, 0.0, 0.0, 0.0,
        1.0,
    ];
    let tr = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, pos[0], pos[1], pos[2], 1.0,
    ];
    mul_matrix(mul_matrix(mul_matrix(mul_matrix(sc, rz), rx), ry), tr)
}

pub(super) fn build_lookat(from: [f64; 3], to: [f64; 3], up: [f64; 3]) -> [f64; 16] {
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
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
            .sqrt()
            .max(f64::EPSILON);
        [v[0] / len, v[1] / len, v[2] / len]
    };
    let z = norm(sub(to, from));
    let x = norm(cross(up, z));
    let y = cross(z, x);
    [
        x[0],
        y[0],
        z[0],
        0.0,
        x[1],
        y[1],
        z[1],
        0.0,
        x[2],
        y[2],
        z[2],
        0.0,
        -dot(x, from),
        -dot(y, from),
        -dot(z, from),
        1.0,
    ]
}

pub(super) fn invert_matrix(m: [f64; 16]) -> [f64; 16] {
    let mut inv = [0.0; 16];
    inv[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15]
        + m[9] * m[7] * m[14]
        + m[13] * m[6] * m[11]
        - m[13] * m[7] * m[10];
    inv[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15]
        - m[8] * m[7] * m[14]
        - m[12] * m[6] * m[11]
        + m[12] * m[7] * m[10];
    inv[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15]
        + m[8] * m[7] * m[13]
        + m[12] * m[5] * m[11]
        - m[12] * m[7] * m[9];
    inv[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14]
        - m[8] * m[6] * m[13]
        - m[12] * m[5] * m[10]
        + m[12] * m[6] * m[9];
    inv[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15]
        - m[9] * m[3] * m[14]
        - m[13] * m[2] * m[11]
        + m[13] * m[3] * m[10];
    inv[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15]
        + m[8] * m[3] * m[14]
        + m[12] * m[2] * m[11]
        - m[12] * m[3] * m[10];
    inv[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15]
        - m[8] * m[3] * m[13]
        - m[12] * m[1] * m[11]
        + m[12] * m[3] * m[9];
    inv[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14]
        + m[8] * m[2] * m[13]
        + m[12] * m[1] * m[10]
        - m[12] * m[2] * m[9];
    inv[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15]
        + m[5] * m[3] * m[14]
        + m[13] * m[2] * m[7]
        - m[13] * m[3] * m[6];
    inv[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15]
        - m[4] * m[3] * m[14]
        - m[12] * m[2] * m[7]
        + m[12] * m[3] * m[6];
    inv[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15]
        + m[4] * m[3] * m[13]
        + m[12] * m[1] * m[7]
        - m[12] * m[3] * m[5];
    inv[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14]
        - m[4] * m[2] * m[13]
        - m[12] * m[1] * m[6]
        + m[12] * m[2] * m[5];
    inv[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11]
        - m[5] * m[3] * m[10]
        - m[9] * m[2] * m[7]
        + m[9] * m[3] * m[6];
    inv[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11]
        + m[4] * m[3] * m[10]
        + m[8] * m[2] * m[7]
        - m[8] * m[3] * m[6];
    inv[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11]
        - m[4] * m[3] * m[9]
        - m[8] * m[1] * m[7]
        + m[8] * m[3] * m[5];
    inv[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10]
        + m[4] * m[2] * m[9]
        + m[8] * m[1] * m[6]
        - m[8] * m[2] * m[5];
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

pub(super) const GM_UNIX_EPOCH_DAYS: f64 = 25569.0; // Days from 1899-12-30 to 1970-01-01

pub(crate) fn now_datetime_parts() -> (i32, i32, i32, i32, i32, i32, i32, i32) {
    decode_gm_datetime(current_gm_datetime())
}

pub(super) fn current_gm_datetime() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    #[cfg(target_arch = "wasm32")]
    let secs = 1_700_000_000.0;
    GM_UNIX_EPOCH_DAYS + secs / 86_400.0
}

pub(super) fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub(super) fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

pub(super) fn days_from_civil(year: i32, month: i32, day: i32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(super) fn civil_from_days(z: i64) -> (i32, i32, i32) {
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

pub(super) fn encode_gm_datetime(y: i32, m: i32, d: i32, hh: i32, mm: i32, ss: i32) -> f64 {
    let unix_days = days_from_civil(y, m.clamp(1, 12), d.clamp(1, 31)) as f64;
    let frac = (f64::from(hh) * 3600.0 + f64::from(mm) * 60.0 + f64::from(ss)) / 86_400.0;
    GM_UNIX_EPOCH_DAYS + unix_days + frac
}

pub(super) fn decode_gm_datetime(dt: f64) -> (i32, i32, i32, i32, i32, i32, i32, i32) {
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

pub(super) fn animcurve_channel_to_value(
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
    map.insert(
        Arc::from("__channel_index"),
        Value::Int(channel_index as i32),
    );
    Value::object(map)
}

pub(super) fn animcurve_to_value(curve_id: i32, curve: &crate::game::AnimCurve) -> Value {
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

pub(super) fn deep_clone_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::array(items.borrow().iter().map(deep_clone_value).collect()),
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

pub(super) fn runtime_provenance_notice() -> Arc<str> {
    const ENCODED: &[u8] = &[
        0xC2, 0xDB, 0xB1, 0xB5, 0xC4, 0x88, 0x78, 0x3C, 0x51, 0x1E, 0x0C, 0x0F, 0x01, 0xFB, 0xE1,
        0xCD, 0xD2, 0xAE, 0xA3, 0xC8, 0xD1, 0x49, 0x32, 0x0C, 0x0F, 0x7E, 0x6D, 0x46, 0xA1, 0xDB,
        0xCB, 0xDB, 0xB7, 0xF6, 0xAF, 0x99, 0x7B, 0x7B, 0x52, 0x58, 0x2C, 0x7E, 0x13, 0xA0, 0xD6,
        0xEC, 0xE6, 0xE4, 0x92, 0xB6, 0xBB, 0x25, 0x2A, 0x04, 0x0B, 0x6C, 0x21, 0x4E, 0x17, 0xE4,
        0xD5, 0xC2, 0xB0, 0xEE, 0xCA, 0xD9, 0x60, 0x71, 0x5D, 0x52, 0x3E, 0x3E, 0x43, 0x1D, 0xE0,
        0xCD, 0x9E, 0x8B, 0xBB, 0x8B, 0x87, 0x4E, 0x76, 0x5A, 0x58, 0x33, 0x3F, 0x0D, 0x52, 0xE9,
        0xF2, 0xC6, 0xAC, 0xFF, 0x91, 0x87,
    ];
    let bytes: Vec<u8> = ENCODED
        .iter()
        .enumerate()
        .map(|(i, &b)| b ^ 0xA5u8.wrapping_add((i as u8).wrapping_mul(17)))
        .collect();
    Arc::from(String::from_utf8_lossy(&bytes).into_owned())
}
