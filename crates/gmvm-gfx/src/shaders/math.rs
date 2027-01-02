use super::ShaderImage;
use crate::graphics::Canvas;
use crate::graphics::{Graphics, ImageView};
use crate::raster::div255;
use crate::render_state::{RenderState, TextureRef};

pub(super) fn sample_uv_f32(
    img: ImageView<'_>,
    u: f64,
    v: f64,
    linear: bool,
    wrap: bool,
) -> [f32; 4] {
    let p = sample_uv_u8(img, u, v, linear, wrap);
    [
        f32::from(p[0]) / 255.0,
        f32::from(p[1]) / 255.0,
        f32::from(p[2]) / 255.0,
        f32::from(p[3]) / 255.0,
    ]
}

#[inline(always)]
pub(super) fn sample_uv_u8(
    img: ImageView<'_>,
    u: f64,
    v: f64,
    linear: bool,
    wrap: bool,
) -> [u8; 4] {
    if img.width == 0 || img.height == 0 {
        return [0; 4];
    }
    let u = if wrap {
        u.rem_euclid(1.0)
    } else {
        u.clamp(0.0, 1.0 - 1e-7)
    };
    let v = if wrap {
        v.rem_euclid(1.0)
    } else {
        v.clamp(0.0, 1.0 - 1e-7)
    };
    if !linear {
        let x = ((u * img.width as f64) as usize).min(img.width - 1);
        let y = ((v * img.height as f64) as usize).min(img.height - 1);
        return img.pixel(x, y);
    }
    img.sample(
        [u * img.width as f64, v * img.height as f64],
        [0.0, 0.0, img.width as f64, img.height as f64],
        true,
    )
    .unwrap_or([0, 0, 0, 0])
}

#[inline(always)]
pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline(always)]
pub(super) fn rgb_to_hsv_f32(c: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = c;
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let d = max_c - min_c;
    let e = 1e-5f32;
    let h = if d < e {
        0.0
    } else if max_c == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max_c == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    [h, d / (max_c + e), max_c]
}

#[inline(always)]
pub(super) fn hsv_to_rgb_f32(c: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = c;
    let k = [1.0f32, 2.0 / 3.0, 1.0 / 3.0];
    [
        v * (1.0
            + s * ((((h + k[0]).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0) - 1.0)),
        v * (1.0
            + s * ((((h + k[1]).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0) - 1.0)),
        v * (1.0
            + s * ((((h + k[2]).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0) - 1.0)),
    ]
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_pal_swapper_entries(
    pal: ImageView<'_>,
    u0: f64,
    v0: f64,
    v1: f64,
    px_w: f64,
    px_h: f64,
    pal_id: f64,
    max_cap: usize,
) -> Vec<([u8; 4], [u8; 4])> {
    if px_h <= 0.0 || v1 <= v0 {
        return Vec::new();
    }
    let step_idx = (pal_id + 1.0).floor();
    let frac = pal_id.rem_euclid(1.0) as f32;
    let u_hi = u0 + px_w * step_idx;
    let u_lo = u_hi - px_w;
    let mut entries = Vec::new();
    let max_rows = (((v1 - v0) / px_h).round() as usize).min(max_cap);
    for row in 0..max_rows {
        let y = v0 + (row as f64) * px_h;
        if y >= v1 - px_h * 0.25 {
            break;
        }
        let src_c = sample_nearest_uv(pal, u0, y);
        let dst_lo = sample_nearest_uv(pal, u_lo, y);
        let dst_c = if frac <= 1e-6 {
            dst_lo
        } else {
            let dst_hi = sample_nearest_uv(pal, u_hi, y);
            let inv = 1.0 - frac;
            [
                (f32::from(dst_lo[0]) * inv + f32::from(dst_hi[0]) * frac).round() as u8,
                (f32::from(dst_lo[1]) * inv + f32::from(dst_hi[1]) * frac).round() as u8,
                (f32::from(dst_lo[2]) * inv + f32::from(dst_hi[2]) * frac).round() as u8,
                (f32::from(dst_lo[3]) * inv + f32::from(dst_hi[3]) * frac).round() as u8,
            ]
        };
        entries.push((src_c, dst_c));
    }
    entries
}

#[inline(always)]
pub(super) fn float_to_u8(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline(always)]
pub(super) fn f32_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline(always)]
pub(super) fn mul_rgba(a: [u8; 4], b: [u8; 4]) -> [u8; 4] {
    [
        div255(u32::from(a[0]) * u32::from(b[0])),
        div255(u32::from(a[1]) * u32::from(b[1])),
        div255(u32::from(a[2]) * u32::from(b[2])),
        div255(u32::from(a[3]) * u32::from(b[3])),
    ]
}

#[inline(always)]
pub(super) fn lerp_rgb_f32(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let inv = 1.0 - t;
    [
        (f32::from(a[0]) * inv + f32::from(b[0]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(a[1]) * inv + f32::from(b[1]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(a[2]) * inv + f32::from(b[2]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
    ]
}

pub(super) fn resolve_shader_image<'a>(
    graphics: &'a Graphics,
    render: &RenderState,
    app_canvas: Option<&Canvas>,
    tex: TextureRef,
    use_subregion: bool,
) -> Option<(ShaderImage<'a>, [f64; 4])> {
    match tex {
        TextureRef::Surface(id) => {
            let canvas = if id == 0 {
                app_canvas
            } else {
                render.surface(id)
            }?;
            let (w, h) = canvas.dimensions();
            Some((
                ShaderImage::Owned {
                    width: w as usize,
                    height: h as usize,
                    rgba: canvas.pixels().to_vec(),
                },
                [0.0, 0.0, f64::from(w), f64::from(h)],
            ))
        }
        other => {
            let (view, rect) = graphics
                .resolve_texture_image(other, None, use_subregion)
                .ok()??;
            Some((ShaderImage::Borrowed(view), rect))
        }
    }
}

#[inline]
pub(super) fn sample_nearest_uv(img: ImageView<'_>, u: f64, v: f64) -> [u8; 4] {
    if img.width == 0 || img.height == 0 {
        return [0, 0, 0, 0];
    }
    let ix =
        ((u * img.width as f64 + 1e-4).floor() as isize).clamp(0, img.width as isize - 1) as usize;
    let iy = ((v * img.height as f64 + 1e-4).floor() as isize).clamp(0, img.height as isize - 1)
        as usize;
    img.pixel(ix, iy)
}

#[inline]
pub(super) fn sample_wrap_rgb(img: ImageView<'_>, u: f64, v: f64) -> [f64; 3] {
    if img.width == 0 || img.height == 0 {
        return [0.0; 3];
    }
    let ix = ((u.rem_euclid(1.0) * img.width as f64).floor() as usize).min(img.width - 1);
    let iy = ((v.rem_euclid(1.0) * img.height as f64).floor() as usize).min(img.height - 1);
    let p = img.pixel(ix, iy);
    [
        f64::from(p[0]) / 255.0,
        f64::from(p[1]) / 255.0,
        f64::from(p[2]) / 255.0,
    ]
}

#[inline]
pub(super) fn rgb_to_yuv_uv(r: f32, g: f32, b: f32) -> (f32, f32) {
    (
        r * -0.169 + g * -0.331 + b * 0.5 + 0.5,
        r * 0.5 + g * -0.419 + b * -0.081 + 0.5,
    )
}
