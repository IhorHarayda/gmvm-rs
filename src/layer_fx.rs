//! GameMaker Layer FX / Filters post-processing effects.
//!
//! Applies standard GameMaker `_filter_*` and `_effect_*` layer filters to a `Canvas`
//! during layer rendering using the parameters configured via `fx_create` / `fx_set_parameter`.

#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::graphics::Canvas;
use crate::Value;

fn get_f32(fx: &Value, key: &str, default: f32) -> f32 {
    if let Value::Struct(s) = fx {
        if let Some(v) = s.borrow().get(key) {
            return v.real() as f32;
        }
    }
    default
}

fn get_vec4(fx: &Value, key: &str, default: [f32; 4]) -> [f32; 4] {
    if let Value::Struct(s) = fx {
        if let Some(v) = s.borrow().get(key) {
            match v {
                Value::Array(arr) => {
                    let a = arr.borrow();
                    return [
                        a.first().map(Value::real).unwrap_or(f64::from(default[0])) as f32,
                        a.get(1).map(Value::real).unwrap_or(f64::from(default[1])) as f32,
                        a.get(2).map(Value::real).unwrap_or(f64::from(default[2])) as f32,
                        a.get(3).map(Value::real).unwrap_or(f64::from(default[3])) as f32,
                    ];
                }
                other => {
                    let scalar = other.real() as f32;
                    return [scalar, scalar, scalar, 1.0];
                }
            }
        }
    }
    default
}

fn get_vec2(fx: &Value, key: &str, default: [f32; 2]) -> [f32; 2] {
    if let Value::Struct(s) = fx {
        if let Some(v) = s.borrow().get(key) {
            if let Value::Array(arr) = v {
                let a = arr.borrow();
                return [
                    a.first().map(Value::real).unwrap_or(f64::from(default[0])) as f32,
                    a.get(1).map(Value::real).unwrap_or(f64::from(default[1])) as f32,
                ];
            }
        }
    }
    default
}

fn fx_name(fx: &Value) -> Option<String> {
    if let Value::Struct(s) = fx {
        if let Some(Value::Text(name)) = s.borrow().get("name") {
            return Some(name.to_ascii_lowercase());
        }
    }
    None
}

/// Applies the configured GameMaker layer FX struct to `canvas` in place.
pub fn apply_layer_fx(canvas: &mut Canvas, fx: &Value, time_sec: f32) {
    let Some(name) = fx_name(fx) else {
        return;
    };
    let (w, h) = canvas.dimensions();
    if w == 0 || h == 0 {
        return;
    }

    match name.as_str() {
        "_filter_tintfilter" => {
            let tint = get_vec4(fx, "g_TintCol", [1.0, 1.0, 1.0, 1.0]);
            let pixels = canvas.pixels_mut();
            for px in pixels.chunks_exact_mut(4) {
                px[0] = ((px[0] as f32 * tint[0]).clamp(0.0, 255.0)).round() as u8;
                px[1] = ((px[1] as f32 * tint[1]).clamp(0.0, 255.0)).round() as u8;
                px[2] = ((px[2] as f32 * tint[2]).clamp(0.0, 255.0)).round() as u8;
                px[3] = ((px[3] as f32 * tint[3]).clamp(0.0, 255.0)).round() as u8;
            }
        }
        "_filter_greyscale" | "_filter_grayscale" => {
            let intensity = get_f32(fx, "g_Intensity", 1.0).clamp(0.0, 1.0);
            let pixels = canvas.pixels_mut();
            for px in pixels.chunks_exact_mut(4) {
                let r = px[0] as f32;
                let g = px[1] as f32;
                let b = px[2] as f32;
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                px[0] = (r + (lum - r) * intensity).clamp(0.0, 255.0).round() as u8;
                px[1] = (g + (lum - g) * intensity).clamp(0.0, 255.0).round() as u8;
                px[2] = (b + (lum - b) * intensity).clamp(0.0, 255.0).round() as u8;
            }
        }
        "_filter_desaturate" => {
            let intensity = get_f32(fx, "g_Intensity", 0.5).clamp(0.0, 1.0);
            let pixels = canvas.pixels_mut();
            for px in pixels.chunks_exact_mut(4) {
                let r = px[0] as f32;
                let g = px[1] as f32;
                let b = px[2] as f32;
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                px[0] = (r + (lum - r) * intensity).clamp(0.0, 255.0).round() as u8;
                px[1] = (g + (lum - g) * intensity).clamp(0.0, 255.0).round() as u8;
                px[2] = (b + (lum - b) * intensity).clamp(0.0, 255.0).round() as u8;
            }
        }
        "_filter_colourise" | "_filter_colorise" => {
            let intensity = get_f32(fx, "g_Intensity", 1.0).clamp(0.0, 1.0);
            let tint = get_vec4(fx, "g_TintCol", [1.0, 0.5, 0.2, 1.0]);
            let pixels = canvas.pixels_mut();
            for px in pixels.chunks_exact_mut(4) {
                let r = px[0] as f32;
                let g = px[1] as f32;
                let b = px[2] as f32;
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                let cr = lum * tint[0];
                let cg = lum * tint[1];
                let cb = lum * tint[2];
                px[0] = (r + (cr - r) * intensity).clamp(0.0, 255.0).round() as u8;
                px[1] = (g + (cg - g) * intensity).clamp(0.0, 255.0).round() as u8;
                px[2] = (b + (cb - b) * intensity).clamp(0.0, 255.0).round() as u8;
            }
        }
        "_filter_invert" => {
            let pixels = canvas.pixels_mut();
            for px in pixels.chunks_exact_mut(4) {
                px[0] = 255 - px[0];
                px[1] = 255 - px[1];
                px[2] = 255 - px[2];
            }
        }
        "_filter_posterise" | "_filter_posterize" => {
            let levels = get_f32(fx, "g_Levels", 4.0).max(2.0);
            let step = 255.0 / (levels - 1.0);
            let pixels = canvas.pixels_mut();
            for px in pixels.chunks_exact_mut(4) {
                px[0] = (((px[0] as f32 / step).round() * step).clamp(0.0, 255.0)) as u8;
                px[1] = (((px[1] as f32 / step).round() * step).clamp(0.0, 255.0)) as u8;
                px[2] = (((px[2] as f32 / step).round() * step).clamp(0.0, 255.0)) as u8;
            }
        }
        "_filter_hue_shift" => {
            let shift = get_f32(fx, "g_HueShift", 0.0) * std::f32::consts::TAU;
            let cos_a = shift.cos();
            let sin_a = shift.sin();
            let pixels = canvas.pixels_mut();
            for px in pixels.chunks_exact_mut(4) {
                let r = px[0] as f32 / 255.0;
                let g = px[1] as f32 / 255.0;
                let b = px[2] as f32 / 255.0;
                // YIQ hue rotation
                let y = 0.299 * r + 0.587 * g + 0.114 * b;
                let i = 0.596 * r - 0.274 * g - 0.322 * b;
                let q = 0.211 * r - 0.523 * g + 0.312 * b;
                let ni = i * cos_a - q * sin_a;
                let nq = i * sin_a + q * cos_a;
                let nr = y + 0.956 * ni + 0.621 * nq;
                let ng = y - 0.272 * ni - 0.647 * nq;
                let nb = y - 1.106 * ni + 1.703 * nq;
                px[0] = (nr.clamp(0.0, 1.0) * 255.0).round() as u8;
                px[1] = (ng.clamp(0.0, 1.0) * 255.0).round() as u8;
                px[2] = (nb.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        "_filter_pixelate" => {
            let cell = get_f32(fx, "g_CellSize", 8.0).max(1.0).round() as usize;
            if cell <= 1 {
                return;
            }
            let (wu, hu) = (w as usize, h as usize);
            let src = canvas.pixels().to_vec();
            let dst = canvas.pixels_mut();
            for y in 0..hu {
                let sy = (y / cell) * cell;
                for x in 0..wu {
                    let sx = (x / cell) * cell;
                    let si = (sy * wu + sx) * 4;
                    let di = (y * wu + x) * 4;
                    dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
            }
        }
        "_filter_vignette" => {
            let edges = get_vec2(fx, "g_VignetteEdges", [0.4, 0.8]);
            let inner = get_f32(fx, "g_VignetteInner", edges[0]);
            let outer = get_f32(fx, "g_VignetteOuter", edges[1]).max(inner + 1e-4);
            let col = get_vec4(fx, "g_VignetteColour", [0.0, 0.0, 0.0, 1.0]);
            let strength = get_f32(fx, "g_VignetteStrength", 1.0).clamp(0.0, 1.0);
            let (wu, hu) = (w as usize, h as usize);
            let wf = wu as f32;
            let hf = hu as f32;
            let pixels = canvas.pixels_mut();
            for y in 0..hu {
                let ny = ((y as f32 + 0.5) / hf - 0.5) * 2.0;
                for x in 0..wu {
                    let nx = ((x as f32 + 0.5) / wf - 0.5) * 2.0;
                    let dist = (nx * nx + ny * ny).sqrt();
                    let t = ((dist - inner) / (outer - inner)).clamp(0.0, 1.0);
                    let smooth = t * t * (3.0 - 2.0 * t) * strength;
                    let idx = (y * wu + x) * 4;
                    pixels[idx] = (pixels[idx] as f32 * (1.0 - smooth) + col[0] * 255.0 * smooth)
                        .clamp(0.0, 255.0)
                        .round() as u8;
                    pixels[idx + 1] =
                        (pixels[idx + 1] as f32 * (1.0 - smooth) + col[1] * 255.0 * smooth)
                            .clamp(0.0, 255.0)
                            .round() as u8;
                    pixels[idx + 2] =
                        (pixels[idx + 2] as f32 * (1.0 - smooth) + col[2] * 255.0 * smooth)
                            .clamp(0.0, 255.0)
                            .round() as u8;
                }
            }
        }
        "_filter_box_blur" | "_filter_linear_blur" => {
            let radius = get_f32(fx, "g_Radius", 2.0)
                .max(get_f32(fx, "g_BlurRadius", 2.0))
                .clamp(1.0, 8.0)
                .round() as isize;
            let (wu, hu) = (w as usize, h as usize);
            let src = canvas.pixels().to_vec();
            let dst = canvas.pixels_mut();
            // Separable horizontal then vertical pass.
            let mut tmp = vec![0u8; src.len()];
            let count = (radius * 2 + 1) as u32;
            for y in 0..hu {
                for x in 0..wu {
                    let mut sum = [0u32; 4];
                    for dx in -radius..=radius {
                        let sx = (x as isize + dx).clamp(0, wu as isize - 1) as usize;
                        let si = (y * wu + sx) * 4;
                        for c in 0..4 {
                            sum[c] += u32::from(src[si + c]);
                        }
                    }
                    let di = (y * wu + x) * 4;
                    for c in 0..4 {
                        tmp[di + c] = (sum[c] / count) as u8;
                    }
                }
            }
            for y in 0..hu {
                for x in 0..wu {
                    let mut sum = [0u32; 4];
                    for dy in -radius..=radius {
                        let sy = (y as isize + dy).clamp(0, hu as isize - 1) as usize;
                        let si = (sy * wu + x) * 4;
                        for c in 0..4 {
                            sum[c] += u32::from(tmp[si + c]);
                        }
                    }
                    let di = (y * wu + x) * 4;
                    for c in 0..4 {
                        dst[di + c] = (sum[c] / count) as u8;
                    }
                }
            }
        }
        "_filter_screenshake" => {
            let mag = get_f32(fx, "g_Magnitude", 4.0);
            let speed = get_f32(fx, "g_ShakeSpeed", 30.0);
            let ox = ((time_sec * speed).sin() * mag).round() as isize;
            let oy = ((time_sec * speed * 1.37).cos() * mag).round() as isize;
            if ox == 0 && oy == 0 {
                return;
            }
            let (wu, hu) = (w as usize, h as usize);
            let src = canvas.pixels().to_vec();
            let dst = canvas.pixels_mut();
            for y in 0..hu {
                let sy = (y as isize + oy).clamp(0, hu as isize - 1) as usize;
                for x in 0..wu {
                    let sx = (x as isize + ox).clamp(0, wu as isize - 1) as usize;
                    let si = (sy * wu + sx) * 4;
                    let di = (y * wu + x) * 4;
                    dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
            }
        }
        "_filter_heathaze" | "_filter_underwater" | "_filter_ripples" => {
            let amount = get_f32(fx, "g_DistortAmount", 4.0);
            let scale = get_f32(fx, "g_Scale", 0.05).max(0.001);
            let speed = get_f32(fx, "g_Speed", 3.0);
            let (wu, hu) = (w as usize, h as usize);
            let src = canvas.pixels().to_vec();
            let dst = canvas.pixels_mut();
            for y in 0..hu {
                let dx = ((y as f32 * scale + time_sec * speed).sin() * amount).round() as isize;
                for x in 0..wu {
                    let dy = ((x as f32 * scale + time_sec * speed * 0.7).cos() * amount * 0.5)
                        .round() as isize;
                    let sx = (x as isize + dx).clamp(0, wu as isize - 1) as usize;
                    let sy = (y as isize + dy).clamp(0, hu as isize - 1) as usize;
                    let si = (sy * wu + sx) * 4;
                    let di = (y * wu + x) * 4;
                    dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
                }
            }
        }
        "_filter_rgbnoise" => {
            let amount = get_f32(fx, "g_NoiseAmount", 0.15).clamp(0.0, 1.0) * 255.0;
            let seed = (time_sec * 1000.0) as u32;
            let pixels = canvas.pixels_mut();
            for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
                let h0 = hash_u32(i as u32 ^ seed);
                let n0 = ((h0 & 0xff) as f32 / 255.0 - 0.5) * amount;
                let n1 = (((h0 >> 8) & 0xff) as f32 / 255.0 - 0.5) * amount;
                let n2 = (((h0 >> 16) & 0xff) as f32 / 255.0 - 0.5) * amount;
                px[0] = (px[0] as f32 + n0).clamp(0.0, 255.0).round() as u8;
                px[1] = (px[1] as f32 + n1).clamp(0.0, 255.0).round() as u8;
                px[2] = (px[2] as f32 + n2).clamp(0.0, 255.0).round() as u8;
            }
        }
        _ => {}
    }
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::Color;
    use crate::value::Variables;
    use std::sync::Arc;

    #[test]
    fn tint_and_greyscale_layer_fx_modify_canvas() {
        let mut canvas = Canvas::new(4, 4).unwrap();
        canvas.clear(Color(0x0000_00ff), 1.0); // pure red (255, 0, 0, 255)

        let mut map = Variables::default();
        map.insert(Arc::from("name"), Value::Text(Arc::from("_filter_tintfilter")));
        map.insert(
            Arc::from("g_TintCol"),
            Value::array(vec![Value::Real(0.5), Value::Real(1.0), Value::Real(1.0), Value::Real(1.0)]),
        );
        let fx = Value::object(map);
        apply_layer_fx(&mut canvas, &fx, 0.0);
        assert_eq!(canvas.pixels()[0], 128);
        assert_eq!(canvas.pixels()[1], 0);
        assert_eq!(canvas.pixels()[2], 0);

        let mut gmap = Variables::default();
        gmap.insert(Arc::from("name"), Value::Text(Arc::from("_filter_greyscale")));
        gmap.insert(Arc::from("g_Intensity"), Value::Real(1.0));
        apply_layer_fx(&mut canvas, &Value::object(gmap), 0.0);
        assert_eq!(canvas.pixels()[0], canvas.pixels()[1]);
        assert_eq!(canvas.pixels()[1], canvas.pixels()[2]);
    }
}
