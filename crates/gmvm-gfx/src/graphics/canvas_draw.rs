use super::*;

impl Canvas {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let count = pixel_count(width, height)?;
        Ok(Self {
            width,
            height,
            pixels: vec![0; count * 4],
            depth_buffer: Vec::new(),
            projection: Projection::default(),
            matrix_mvp: None,
            viewport_rect: [0.0, 0.0, f64::from(width), f64::from(height)],
            clip: [0, 0, width as i32, height as i32],
            raster: RasterState::default(),
        })
    }

    #[inline(always)]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[inline(always)]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn clear_depth(&mut self) {
        if !self.depth_buffer.is_empty() {
            self.depth_buffer.fill(1.0);
        }
    }

    #[inline]
    pub(super) fn ensure_depth_buffer(&mut self) {
        let len = (self.width as usize) * (self.height as usize);
        if self.depth_buffer.len() != len {
            self.depth_buffer.resize(len, 1.0);
        }
    }

    pub fn set_matrices_3d(
        &mut self,
        world: [f64; 16],
        view: [f64; 16],
        proj: [f64; 16],
        viewport: [f64; 4],
    ) {
        let wv = mul_mat4_f64(view, world);
        self.matrix_mvp = Some(mul_mat4_f64(proj, wv));
        self.viewport_rect = viewport;
    }

    pub fn clear_matrices_3d(&mut self) {
        self.matrix_mvp = None;
    }

    #[inline(always)]
    pub fn has_matrices_3d(&self) -> bool {
        self.matrix_mvp.is_some()
    }

    #[inline(always)]
    pub fn projection_forward(&self) -> [f64; 6] {
        self.projection.forward_matrix()
    }

    #[inline(always)]
    pub fn clip_rect(&self) -> [i32; 4] {
        self.clip
    }

    #[inline]
    pub fn project_3d(&self, pos: [f64; 3]) -> Option<[f64; 3]> {
        if let Some(m) = self.matrix_mvp {
            let cx = m[0] * pos[0] + m[4] * pos[1] + m[8] * pos[2] + m[12];
            let cy = m[1] * pos[0] + m[5] * pos[1] + m[9] * pos[2] + m[13];
            let cz = m[2] * pos[0] + m[6] * pos[1] + m[10] * pos[2] + m[14];
            let cw = m[3] * pos[0] + m[7] * pos[1] + m[11] * pos[2] + m[15];
            if !cw.is_finite() || cw <= 1e-6 {
                return None;
            }
            let inv_w = 1.0 / cw;
            let ndc_x = cx * inv_w;
            let ndc_y = cy * inv_w;
            let ndc_z = cz * inv_w;
            let [vx, vy, vw, vh] = self.viewport_rect;
            let sx = vx + (ndc_x * 0.5 + 0.5) * vw;
            let sy = vy + (0.5 - ndc_y * 0.5) * vh;
            let sz = (ndc_z * 0.5 + 0.5).clamp(0.0, 1.0);
            Some([sx, sy, sz])
        } else {
            let p = self.projection.to_device([pos[0], pos[1]]);
            let sz = (pos[2] / 32000.0 + 0.5).clamp(0.0, 1.0);
            Some([p[0], p[1], sz])
        }
    }

    #[inline(always)]
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    #[inline]
    pub fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return [0; 4];
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels[at..at + 4].try_into().unwrap()
    }

    pub fn crop(
        &self,
        [x, y, width, height]: [i32; 4],
        remove_background: bool,
        smooth: bool,
    ) -> Result<Self> {
        let mut image = Self::new(width.max(0) as u32, height.max(0) as u32)?;
        let background = self.pixel(x, y.saturating_add(height - 1));
        for dy in 0..height {
            for dx in 0..width {
                let mut pixel = self.pixel(x.saturating_add(dx), y.saturating_add(dy));
                if remove_background && pixel[..3] == background[..3] {
                    pixel[3] = 0;
                }
                let at = (dy as usize * width as usize + dx as usize) * 4;
                image.pixels[at..at + 4].copy_from_slice(&pixel);
            }
        }
        if smooth && remove_background {
            let mut softened = image.pixels.clone();
            for y in 0..height {
                for x in 0..width {
                    if image.pixel(x, y)[3] == 0 {
                        continue;
                    }
                    let count = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                        .into_iter()
                        .filter(|(dx, dy)| image.pixel(x + dx, y + dy)[3] != 0)
                        .count();
                    let at = (y as usize * width as usize + x as usize) * 4 + 3;
                    softened[at] = (usize::from(softened[at]) * (4 + count) / 8) as u8;
                }
            }
            image.pixels = softened;
        }
        Ok(image)
    }

    pub fn write_png(&self, writer: impl Write) -> Result<()> {
        let mut encoder = png::Encoder::new(BufWriter::new(writer), self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| Error::new(err.to_string()))?;
        writer
            .write_image_data(&self.pixels)
            .map_err(|err| Error::new(err.to_string()))
    }

    #[inline]
    pub fn clear(&mut self, color: Color, alpha: f64) {
        self.clear_depth();
        let t = crate::profile::start();
        let rgba = color.rgba(alpha);
        fill_rgba(&mut self.pixels, rgba);
        crate::profile::record(t, "gfx.clear", (self.pixels.len() / 4) as u64);
    }

    pub fn copy_from(&mut self, source: &Self) {
        if self.dimensions() == source.dimensions() {
            self.pixels.copy_from_slice(&source.pixels);
        } else {
            let w = self.width as usize;
            let sw = source.width as usize;
            let sh = source.height as usize;
            let sx_lut: Vec<usize> = (0..w).map(|x| ((2 * x + 1) * sw / (2 * w)) * 4).collect();
            for y in 0..self.height as usize {
                let srow = ((2 * y + 1) * sh / (2 * self.height as usize)) * sw * 4;
                let drow = y * w * 4;
                let dst_line = &mut self.pixels[drow..drow + w * 4];
                for (dst_px, &sx_off) in dst_line.chunks_exact_mut(4).zip(&sx_lut) {
                    dst_px.copy_from_slice(&source.pixels[srow + sx_off..srow + sx_off + 4]);
                }
            }
        }
    }

    pub fn blit_fit(&mut self, source: &Self) {
        if self.dimensions() == source.dimensions() {
            self.pixels.copy_from_slice(&source.pixels);
            return;
        }
        let dw = self.width as usize;
        let dh = self.height as usize;
        let sw = source.width as usize;
        let sh = source.height as usize;
        if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
            return;
        }
        let scale = (dw as f64 / sw as f64).min(dh as f64 / sh as f64);
        let fit_w = ((sw as f64 * scale).round() as usize).clamp(1, dw);
        let fit_h = ((sh as f64 * scale).round() as usize).clamp(1, dh);
        let ox = (dw - fit_w) / 2;
        let oy = (dh - fit_h) / 2;
        if fit_w == sw && fit_h == sh {
            for y in 0..fit_h {
                let srow = y * sw * 4;
                let drow = ((oy + y) * dw + ox) * 4;
                self.pixels[drow..drow + fit_w * 4]
                    .copy_from_slice(&source.pixels[srow..srow + fit_w * 4]);
            }
            return;
        }
        let sx_lut: Vec<usize> = (0..fit_w)
            .map(|x| ((2 * x + 1) * sw / (2 * fit_w)).min(sw - 1) * 4)
            .collect();
        for y in 0..fit_h {
            let sy = ((2 * y + 1) * sh / (2 * fit_h)).min(sh - 1);
            let srow = sy * sw * 4;
            let drow = ((oy + y) * dw + ox) * 4;
            let dst_line = &mut self.pixels[drow..drow + fit_w * 4];
            let src_line = &source.pixels[srow..srow + sw * 4];
            for (dst_px, &sx_off) in dst_line.chunks_exact_mut(4).zip(&sx_lut) {
                dst_px.copy_from_slice(&src_line[sx_off..sx_off + 4]);
            }
        }
    }

    pub fn save_projection_state(&self) -> CanvasProjectionState {
        CanvasProjectionState {
            projection: self.projection,
            matrix_mvp: self.matrix_mvp,
            viewport_rect: self.viewport_rect,
            clip: self.clip,
        }
    }

    pub fn restore_projection_state(&mut self, state: CanvasProjectionState) {
        self.projection = state.projection;
        self.matrix_mvp = state.matrix_mvp;
        self.viewport_rect = state.viewport_rect;
        self.clip = state.clip;
    }

    pub fn reset_projection(&mut self) {
        self.projection = Projection::default();
        self.matrix_mvp = None;
        self.viewport_rect = [0.0, 0.0, f64::from(self.width), f64::from(self.height)];
        self.clip = [0, 0, self.width as i32, self.height as i32];
    }

    pub fn set_projection(&mut self, projection: Projection, [x, y, w, h]: [f64; 4]) {
        self.projection = projection;
        let limit = [f64::from(self.width), f64::from(self.height)];
        let edges = [x, y, x + w, y + h];
        self.clip = std::array::from_fn(|i| edges[i].round().clamp(0.0, limit[i % 2]) as i32);
    }

    pub fn clear_view(&mut self, color: Color) {
        let [left, top, right, bottom] = self.clip.map(|v| v as usize);
        let rgba = color.rgba(1.0);
        if left == 0 && top == 0 && right == self.width as usize && bottom == self.height as usize {
            fill_rgba(&mut self.pixels, rgba);
            return;
        }
        let stride = self.width as usize;
        for y in top..bottom {
            let row = y * stride;
            fill_rgba(&mut self.pixels[(row + left) * 4..(row + right) * 4], rgba);
        }
    }

    pub fn fill_clip(&mut self, color: Color, alpha: f64) {
        if alpha <= 0.0 {
            return;
        }
        let [left, top, right, bottom] = self.clip;
        if left >= right || top >= bottom {
            return;
        }
        let default_overwrite = self.raster.color_mask == [true; 4]
            && !self.raster.alpha_test
            && self.raster.fog.is_none()
            && (!self.raster.blend
                || (self.raster.factors == [5, 6, 5, 6] && self.raster.equations == [1, 1]));
        if alpha >= 1.0 && default_overwrite {
            self.clear_view(color);
            return;
        }
        let rgba = color.rgba(alpha);
        let stride = self.width as usize;
        for y in top as usize..bottom as usize {
            let row = y * stride;
            for x in left as usize..right as usize {
                let off = (row + x) * 4;
                self.raster.write(&mut self.pixels[off..off + 4], rgba);
            }
        }
    }

    #[inline]
    pub fn make_opaque(&mut self) {
        const MASK: u64 = 0xFF00_0000_FF00_0000;
        let mut chunks32 = self.pixels.chunks_exact_mut(32);
        for c in &mut chunks32 {
            let v0 = u64::from_le_bytes(c[0..8].try_into().unwrap()) | MASK;
            let v1 = u64::from_le_bytes(c[8..16].try_into().unwrap()) | MASK;
            let v2 = u64::from_le_bytes(c[16..24].try_into().unwrap()) | MASK;
            let v3 = u64::from_le_bytes(c[24..32].try_into().unwrap()) | MASK;
            c[0..8].copy_from_slice(&v0.to_le_bytes());
            c[8..16].copy_from_slice(&v1.to_le_bytes());
            c[16..24].copy_from_slice(&v2.to_le_bytes());
            c[24..32].copy_from_slice(&v3.to_le_bytes());
        }
        for px in chunks32.into_remainder().chunks_exact_mut(4) {
            px[3] = 255;
        }
    }

    pub fn visible_rect(&self) -> [f64; 4] {
        let [l, t, r, b] = self.clip.map(f64::from);
        let points = [[l, t], [r, t], [l, b], [r, b]].map(|p| self.projection.to_world(p));
        let ([left, top], [right, bottom]) = bounds(points);
        [left, top, right - left, bottom - top]
    }

    pub(super) fn device_rect(&self, [x, y, w, h]: [f64; 4]) -> [std::ops::Range<i32>; 2] {
        let points =
            [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(|p| self.projection.to_device(p));
        self.device_bounds(points)
    }

    pub(super) fn device_bounds(&self, points: [[f64; 2]; 4]) -> [std::ops::Range<i32>; 2] {
        let (lo, hi) = bounds(points);
        std::array::from_fn(|axis| {
            let start = (lo[axis].floor() as i32).max(self.clip[axis]);
            let end = (hi[axis].ceil() as i32).min(self.clip[axis + 2]);
            start..end
        })
    }

    #[inline(always)]
    pub fn plot(&mut self, x: i32, y: i32, rgba: [u8; 4]) {
        let [left, top, right, bottom] = self.clip;
        if x < left || y < top || x >= right || y >= bottom {
            return;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        self.raster
            .write(&mut self.pixels[offset..offset + 4], rgba);
    }

    pub fn line(&mut self, from: [f64; 2], to: [f64; 2], color: Color, alpha: f64) {
        self.line_color(from, to, [color.rgba(alpha); 2]);
    }

    pub fn line_color(&mut self, from: [f64; 2], to: [f64; 2], colors: [[u8; 4]; 2]) {
        let from = self.projection.to_device(from);
        let to = self.projection.to_device(to);
        let delta = [to[0] - from[0], to[1] - from[1]];
        let mut near: f64 = 0.0;
        let mut far: f64 = 1.0;
        for axis in 0..2 {
            let min = f64::from(self.clip[axis]);
            let max = f64::from(self.clip[axis + 2] - 1);
            if delta[axis] == 0.0 {
                if !(min..=max).contains(&from[axis]) {
                    return;
                }
            } else {
                let a = (min - from[axis]) / delta[axis];
                let b = (max - from[axis]) / delta[axis];
                near = near.max(a.min(b));
                far = far.min(a.max(b));
            }
        }
        if far < near || !delta.iter().all(|n| n.is_finite()) {
            return;
        }
        let length = ((far - near) * delta[0].abs().max(delta[1].abs())).ceil() as i32;
        let uniform = colors[0] == colors[1];
        for n in 0..=length {
            let t = near + (far - near) * f64::from(n) / f64::from(length.max(1));
            let c = if uniform {
                colors[0]
            } else {
                weighted_color(&colors, [1.0 - t, t])
            };
            self.plot(
                (from[0] + t * delta[0]).round() as i32,
                (from[1] + t * delta[1]).round() as i32,
                c,
            );
        }
    }

    pub fn polygon<const N: usize>(
        &mut self,
        vertices: [[f64; 2]; N],
        colors: [[u8; 4]; N],
        outline: bool,
    ) {
        if outline {
            for i in 0..N {
                let next = (i + 1) % N;
                self.line_color(vertices[i], vertices[next], [colors[i], colors[next]]);
            }
        } else {
            for i in 1..N - 1 {
                self.triangle(
                    [vertices[0], vertices[i], vertices[i + 1]],
                    [colors[0], colors[i], colors[i + 1]],
                );
            }
        }
    }

    fn triangle(&mut self, vertices: [[f64; 2]; 3], mut colors: [[u8; 4]; 3]) {
        let mut points = vertices.map(|point| self.projection.to_device(point));
        let area = edge(points[0], points[1], points[2]);
        if !area.is_finite() || area == 0.0 {
            return;
        }
        if area < 0.0 {
            points.swap(1, 2);
            colors.swap(1, 2);
        }
        let inv_area = 1.0 / area.abs();
        let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let sides = [
            (points[1], points[2]),
            (points[2], points[0]),
            (points[0], points[1]),
        ];
        let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
        let uniform = colors[0] == colors[1] && colors[1] == colors[2];
        // edge(a, b, [x, y]) = (bx - ax) * (y - ay) - (by - ay) * (x - ax)
        // d/dx = -(by - ay), d/dy = (bx - ax)
        let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
        let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
        let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
        let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
        let stride = self.width as usize;
        let raster = self.raster;
        let normal_blend = raster.blend && raster.is_normal_blend();
        let add_blend = raster.blend && raster.is_add_blend();
        if uniform && (normal_blend || add_blend) && colors[0][3] == 0 {
            return;
        }
        let fast_uniform = uniform
            && !raster.alpha_test
            && raster.fog.is_none()
            && raster.color_mask == [true; 4]
            && (normal_blend || add_blend || !raster.blend);
        let c0 = colors[0];
        let c0_a64 = u64::from(c0[3]);
        let c0_sp = rgba_to_lanes(c0) * c0_a64;
        let c0_inv = 255 - c0_a64;
        let c0_add = [
            div255(u32::from(c0[0]) * u32::from(c0[3])),
            div255(u32::from(c0[1]) * u32::from(c0[3])),
            div255(u32::from(c0[2]) * u32::from(c0[3])),
            div255(u32::from(c0[3]) * u32::from(c0[3])),
        ];
        let count = (xs.end - xs.start) as usize;
        let x_start = xs.start as usize;
        for y in ys {
            if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                let f_lo = lo as f64;
                let mut w = [
                    row_w[0] + f_lo * dw_dx[0],
                    row_w[1] + f_lo * dw_dx[1],
                    row_w[2] + f_lo * dw_dx[2],
                ];
                let row_start = (y as usize * stride + x_start + lo) * 4;
                let dst_slice = &mut self.pixels[row_start..row_start + (hi - lo) * 4];
                if fast_uniform {
                    if !raster.blend || (normal_blend && c0[3] == 255) {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                d.copy_from_slice(&c0);
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                        }
                    } else if normal_blend {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                blend_over_swar(d, c0_sp, c0_inv);
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                        }
                    } else {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                d[0] = d[0].saturating_add(c0_add[0]);
                                d[1] = d[1].saturating_add(c0_add[1]);
                                d[2] = d[2].saturating_add(c0_add[2]);
                                d[3] = d[3].saturating_add(c0_add[3]);
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                        }
                    }
                } else if !uniform
                    && !raster.alpha_test
                    && raster.fog.is_none()
                    && raster.color_mask == [true; 4]
                    && (normal_blend || add_blend || !raster.blend)
                {
                    let mut cf = [0.0f32; 4];
                    let mut dcf = [0.0f32; 4];
                    for ch in 0..4 {
                        let v0 = f64::from(colors[0][ch]);
                        let v1 = f64::from(colors[1][ch]);
                        let v2 = f64::from(colors[2][ch]);
                        cf[ch] = ((w[0] * v0 + w[1] * v1 + w[2] * v2) * inv_area) as f32;
                        dcf[ch] =
                            ((dw_dx[0] * v0 + dw_dx[1] * v1 + dw_dx[2] * v2) * inv_area) as f32;
                    }
                    if !raster.blend {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                d[0] = cf[0].clamp(0.0, 255.0).round() as u8;
                                d[1] = cf[1].clamp(0.0, 255.0).round() as u8;
                                d[2] = cf[2].clamp(0.0, 255.0).round() as u8;
                                d[3] = cf[3].clamp(0.0, 255.0).round() as u8;
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                            cf[0] += dcf[0];
                            cf[1] += dcf[1];
                            cf[2] += dcf[2];
                            cf[3] += dcf[3];
                        }
                    } else if add_blend {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                let a = cf[3].clamp(0.0, 255.0).round() as u32;
                                if a != 0 {
                                    let r = cf[0].clamp(0.0, 255.0).round() as u32;
                                    let g = cf[1].clamp(0.0, 255.0).round() as u32;
                                    let b = cf[2].clamp(0.0, 255.0).round() as u32;
                                    d[0] = d[0].saturating_add(div255(r * a));
                                    d[1] = d[1].saturating_add(div255(g * a));
                                    d[2] = d[2].saturating_add(div255(b * a));
                                    d[3] = d[3].saturating_add(div255(a * a));
                                }
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                            cf[0] += dcf[0];
                            cf[1] += dcf[1];
                            cf[2] += dcf[2];
                            cf[3] += dcf[3];
                        }
                    } else {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                let a = cf[3].clamp(0.0, 255.0).round() as u8;
                                if a != 0 {
                                    let c = [
                                        cf[0].clamp(0.0, 255.0).round() as u8,
                                        cf[1].clamp(0.0, 255.0).round() as u8,
                                        cf[2].clamp(0.0, 255.0).round() as u8,
                                        a,
                                    ];
                                    if a == 255 {
                                        d.copy_from_slice(&c);
                                    } else {
                                        let a64 = u64::from(a);
                                        blend_over_swar(d, rgba_to_lanes(c) * a64, 255 - a64);
                                    }
                                }
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                            cf[0] += dcf[0];
                            cf[1] += dcf[1];
                            cf[2] += dcf[2];
                            cf[3] += dcf[3];
                        }
                    }
                } else {
                    for d in dst_slice.chunks_exact_mut(4) {
                        if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                            && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                            && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                        {
                            let c = if uniform {
                                c0
                            } else {
                                weighted_color(
                                    &colors,
                                    [w[0] * inv_area, w[1] * inv_area, w[2] * inv_area],
                                )
                            };
                            raster.write(d, c);
                        }
                        w[0] += dw_dx[0];
                        w[1] += dw_dx[1];
                        w[2] += dw_dx[2];
                    }
                }
            }
            row_w[0] += dw_dy[0];
            row_w[1] += dw_dy[1];
            row_w[2] += dw_dy[2];
        }
    }

    pub fn rectangle(&mut self, a: [f64; 2], b: [f64; 2], outline: bool, color: Color, alpha: f64) {
        if outline {
            let c = [a[0], b[1]];
            let d = [b[0], a[1]];
            for (from, to) in [(a, c), (c, b), (b, d), (d, a)] {
                self.line(from, to, color, alpha);
            }
            return;
        }
        let rgba = color.rgba(alpha);
        if self.raster.alpha_test && rgba[3] <= self.raster.alpha_ref {
            return;
        }
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let [xs, ys] = self.device_rect([l, t, r - l, bot - t]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let normal_blend = self.raster.blend && self.raster.is_normal_blend();
        let add_blend = self.raster.blend && self.raster.is_add_blend();
        let dest_alpha_blend = self.raster.blend && self.raster.is_dest_alpha_blend();
        if (normal_blend || add_blend) && rgba[3] == 0 {
            return;
        }
        let full_mask = self.raster.color_mask == [true; 4];
        let alpha_only_mask = self.raster.color_mask == [false, false, false, true];
        if self.raster.fog.is_none()
            && ((full_mask
                && (!self.raster.blend || normal_blend || add_blend || dest_alpha_blend))
                || (alpha_only_mask && !self.raster.blend))
        {
            if let Some([inv_a, inv_d, inv_tx, inv_ty]) = self.projection.axis_aligned_inverse() {
                let x_start = xs.clone().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                let x_end = xs.clone().rev().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                if let (Some(x0), Some(x1)) = (x_start, x_end) {
                    let stride = self.width as usize;
                    let count = (x1 - x0 + 1) as usize;
                    let opaque = !self.raster.blend || (normal_blend && rgba[3] == 255);
                    let a_u8 = rgba[3];
                    let a_val = u32::from(a_u8);
                    let a64 = u64::from(a_u8);
                    let inv64 = 255 - a64;
                    let s_lanes = rgba_to_lanes(rgba);
                    let s_premul = s_lanes * a64;
                    let add_r = div255(u32::from(rgba[0]) * a_val);
                    let add_g = div255(u32::from(rgba[1]) * a_val);
                    let add_b = div255(u32::from(rgba[2]) * a_val);
                    let add_a = div255(a_val * a_val);
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let px32 = u32::from_ne_bytes(rgba) as u64;
                    let px16 = {
                        let p64 = (px32 | (px32 << 32)).to_ne_bytes();
                        let mut out = [0u8; 16];
                        out[0..8].copy_from_slice(&p64);
                        out[8..16].copy_from_slice(&p64);
                        out
                    };
                    for y in ys {
                        let v = inv_d * (f64::from(y) + 0.5) + inv_ty;
                        if !(t..bot).contains(&v) {
                            continue;
                        }
                        let row = (y as usize * stride + x0 as usize) * 4;
                        let slice = &mut self.pixels[row..row + count * 4];
                        if alpha_only_mask {
                            for px in slice.chunks_exact_mut(4) {
                                px[3] = a_u8;
                            }
                        } else if opaque {
                            fill_rgba(slice, rgba);
                        } else if dest_alpha_blend {
                            let mut chunks = slice.chunks_exact_mut(16);
                            for d16 in &mut chunks {
                                let lo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                let hi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                if ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if ((lo & hi) & ALPHA_MASK) == ALPHA_MASK {
                                    d16.copy_from_slice(&px16);
                                    continue;
                                }
                                for i in 0..4 {
                                    blend_dest_alpha_swar(
                                        &mut d16[i * 4..i * 4 + 4],
                                        s_lanes,
                                        rgba,
                                    );
                                }
                            }
                            for px in chunks.into_remainder().chunks_exact_mut(4) {
                                blend_dest_alpha_swar(px, s_lanes, rgba);
                            }
                        } else if add_blend {
                            for px in slice.chunks_exact_mut(4) {
                                px[0] = px[0].saturating_add(add_r);
                                px[1] = px[1].saturating_add(add_g);
                                px[2] = px[2].saturating_add(add_b);
                                px[3] = px[3].saturating_add(add_a);
                            }
                        } else {
                            for px in slice.chunks_exact_mut(4) {
                                blend_over_swar(px, s_premul, inv64);
                            }
                        }
                    }
                    return;
                }
            }
        }
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                if (l..r).contains(&u) && (t..bot).contains(&v) {
                    self.plot(x, y, rgba);
                }
            }
        }
    }

    pub fn rectangle_color(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        colors: [[u8; 4]; 4],
        outline: bool,
    ) {
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        if !outline && self.raster.fog.is_none() && self.raster.color_mask == [true; 4] {
            let normal_blend = self.raster.blend && self.raster.is_normal_blend();
            let add_blend = self.raster.blend && self.raster.is_add_blend();
            let dest_alpha_blend = self.raster.blend && self.raster.is_dest_alpha_blend();
            let subtract_blend = self.raster.blend && self.raster.is_subtract_blend();
            let vertical_grad = colors[0] == colors[1] && colors[3] == colors[2];
            let horizontal_grad =
                !vertical_grad && colors[0] == colors[3] && colors[1] == colors[2];
            if (vertical_grad || horizontal_grad)
                && (!self.raster.blend
                    || normal_blend
                    || add_blend
                    || dest_alpha_blend
                    || subtract_blend)
                && self.projection.axis_aligned_inverse().is_some()
            {
                let p0 = self.projection.to_device([l, t]);
                let p1 = self.projection.to_device([r, bot]);
                if p0[0].is_finite()
                    && p0[1].is_finite()
                    && p1[0].is_finite()
                    && p1[1].is_finite()
                    && p1[0] > p0[0]
                    && p1[1] > p0[1]
                {
                    let [xs, ys] = self.device_bounds([p0, [p1[0], p0[1]], p1, [p0[0], p1[1]]]);
                    let x0 = xs.clone().find(|&x| {
                        let fx = f64::from(x) + 0.5;
                        fx >= p0[0] && fx < p1[0]
                    });
                    let x1 = xs.clone().rev().find(|&x| {
                        let fx = f64::from(x) + 0.5;
                        fx >= p0[0] && fx < p1[0]
                    });
                    if let (Some(x0), Some(x1)) = (x0, x1) {
                        let stride = self.width as usize;
                        let count = (x1 - x0 + 1) as usize;
                        let alpha_test = self.raster.alpha_test;
                        let alpha_ref = self.raster.alpha_ref;
                        const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                        if vertical_grad {
                            let uniform = colors[0] == colors[3];
                            let inv_h = 1.0 / (p1[1] - p0[1]);
                            for y in ys {
                                let fy = f64::from(y) + 0.5;
                                if fy < p0[1] || fy >= p1[1] {
                                    continue;
                                }
                                let rgba = if uniform {
                                    colors[0]
                                } else {
                                    let frac = (fy - p0[1]) * inv_h;
                                    weighted_color(&[colors[0], colors[3]], [1.0 - frac, frac])
                                };
                                if alpha_test && rgba[3] <= alpha_ref {
                                    continue;
                                }
                                if (normal_blend || add_blend) && rgba[3] == 0 {
                                    continue;
                                }
                                let row = (y as usize * stride + x0 as usize) * 4;
                                let slice = &mut self.pixels[row..row + count * 4];
                                if !self.raster.blend || (normal_blend && rgba[3] == 255) {
                                    fill_rgba(slice, rgba);
                                } else if dest_alpha_blend {
                                    let s_lanes = rgba_to_lanes(rgba);
                                    let px32 = u32::from_ne_bytes(rgba) as u64;
                                    let p64 = (px32 | (px32 << 32)).to_ne_bytes();
                                    let mut px16 = [0u8; 16];
                                    px16[0..8].copy_from_slice(&p64);
                                    px16[8..16].copy_from_slice(&p64);
                                    let mut chunks = slice.chunks_exact_mut(16);
                                    for d16 in &mut chunks {
                                        let lo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                        let hi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                        if ((lo | hi) & ALPHA_MASK) == 0 {
                                            continue;
                                        }
                                        if ((lo & hi) & ALPHA_MASK) == ALPHA_MASK {
                                            d16.copy_from_slice(&px16);
                                            continue;
                                        }
                                        for i in 0..4 {
                                            blend_dest_alpha_swar(
                                                &mut d16[i * 4..i * 4 + 4],
                                                s_lanes,
                                                rgba,
                                            );
                                        }
                                    }
                                    for px in chunks.into_remainder().chunks_exact_mut(4) {
                                        blend_dest_alpha_swar(px, s_lanes, rgba);
                                    }
                                } else if subtract_blend {
                                    let ir = 255 - u32::from(rgba[0]);
                                    let ig = 255 - u32::from(rgba[1]);
                                    let ib = 255 - u32::from(rgba[2]);
                                    let ia = 255 - u32::from(rgba[3]);
                                    for px in slice.chunks_exact_mut(4) {
                                        px[0] = div255(u32::from(px[0]) * ir);
                                        px[1] = div255(u32::from(px[1]) * ig);
                                        px[2] = div255(u32::from(px[2]) * ib);
                                        px[3] = div255(u32::from(px[3]) * ia);
                                    }
                                } else if add_blend {
                                    let a_val = u32::from(rgba[3]);
                                    let add_r = div255(u32::from(rgba[0]) * a_val);
                                    let add_g = div255(u32::from(rgba[1]) * a_val);
                                    let add_b = div255(u32::from(rgba[2]) * a_val);
                                    let add_a = div255(a_val * a_val);
                                    for px in slice.chunks_exact_mut(4) {
                                        px[0] = px[0].saturating_add(add_r);
                                        px[1] = px[1].saturating_add(add_g);
                                        px[2] = px[2].saturating_add(add_b);
                                        px[3] = px[3].saturating_add(add_a);
                                    }
                                } else {
                                    let a64 = u64::from(rgba[3]);
                                    let inv64 = 255 - a64;
                                    let s_premul = rgba_to_lanes(rgba) * a64;
                                    for px in slice.chunks_exact_mut(4) {
                                        blend_over_swar(px, s_premul, inv64);
                                    }
                                }
                            }
                            return;
                        } else {
                            // Horizontal gradient: precompute one row of colors.
                            let inv_w = 1.0 / (p1[0] - p0[0]);
                            let mut row_cols: Vec<[u8; 4]> = Vec::with_capacity(count);
                            for x in x0..=x1 {
                                let frac = (f64::from(x) + 0.5 - p0[0]) * inv_w;
                                row_cols.push(weighted_color(
                                    &[colors[0], colors[1]],
                                    [1.0 - frac, frac],
                                ));
                            }
                            let all_opaque = !self.raster.blend
                                || (normal_blend && colors[0][3] == 255 && colors[1][3] == 255);
                            let row_bytes: Vec<u8> = if all_opaque && !alpha_test {
                                row_cols.iter().flat_map(|c| *c).collect()
                            } else {
                                Vec::new()
                            };
                            for y in ys {
                                let fy = f64::from(y) + 0.5;
                                if fy < p0[1] || fy >= p1[1] {
                                    continue;
                                }
                                let row = (y as usize * stride + x0 as usize) * 4;
                                let slice = &mut self.pixels[row..row + count * 4];
                                if !row_bytes.is_empty() {
                                    slice.copy_from_slice(&row_bytes);
                                } else {
                                    for (&rgba, px) in
                                        row_cols.iter().zip(slice.chunks_exact_mut(4))
                                    {
                                        if alpha_test && rgba[3] <= alpha_ref {
                                            continue;
                                        }
                                        if !self.raster.blend || (normal_blend && rgba[3] == 255) {
                                            px.copy_from_slice(&rgba);
                                        } else if dest_alpha_blend {
                                            blend_dest_alpha_swar(px, rgba_to_lanes(rgba), rgba);
                                        } else if subtract_blend {
                                            px[0] = div255(
                                                u32::from(px[0]) * (255 - u32::from(rgba[0])),
                                            );
                                            px[1] = div255(
                                                u32::from(px[1]) * (255 - u32::from(rgba[1])),
                                            );
                                            px[2] = div255(
                                                u32::from(px[2]) * (255 - u32::from(rgba[2])),
                                            );
                                            px[3] = div255(
                                                u32::from(px[3]) * (255 - u32::from(rgba[3])),
                                            );
                                        } else if add_blend {
                                            if rgba[3] != 0 {
                                                let a_val = u32::from(rgba[3]);
                                                px[0] = px[0].saturating_add(div255(
                                                    u32::from(rgba[0]) * a_val,
                                                ));
                                                px[1] = px[1].saturating_add(div255(
                                                    u32::from(rgba[1]) * a_val,
                                                ));
                                                px[2] = px[2].saturating_add(div255(
                                                    u32::from(rgba[2]) * a_val,
                                                ));
                                                px[3] = px[3].saturating_add(div255(a_val * a_val));
                                            }
                                        } else if rgba[3] != 0 {
                                            let a64 = u64::from(rgba[3]);
                                            blend_over_swar(
                                                px,
                                                rgba_to_lanes(rgba) * a64,
                                                255 - a64,
                                            );
                                        }
                                    }
                                }
                            }
                            return;
                        }
                    }
                    return;
                }
            }
        }
        self.polygon([[l, t], [r, t], [r, bot], [l, bot]], colors, outline);
    }

    pub fn rectangle_shaded(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        outline: bool,
        color: Color,
        alpha: f64,
        shader: &PreparedShader<'_>,
    ) {
        if outline {
            self.rectangle(a, b, true, color, alpha);
            return;
        }
        let rgba = color.rgba(alpha);
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let [xs, ys] = self.device_rect([l, t, r - l, bot - t]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_sh = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let stride = self.width as usize;
        let raster = self.raster;
        let normal_or_add = raster.blend && (raster.is_normal_blend() || raster.is_add_blend());
        let sep_one_zero = raster.blend
            && raster.factors == [2, 1, 5, 6]
            && raster.equations == [1, 1]
            && raster.color_mask == [true; 4]
            && raster.fog.is_none()
            && !raster.alpha_test;

        if let PreparedShader::Ripple {
            center,
            rad,
            banding,
            fading,
        } = shader
        {
            if let Some([inv_a, inv_d, inv_tx, inv_ty]) = self.projection.axis_aligned_inverse() {
                let x_start = xs.clone().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                let x_end = xs.clone().rev().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                if let (Some(x0), Some(x1)) = (x_start, x_end) {
                    let count = (x1 - x0 + 1) as usize;
                    let r_cur = rad[0];
                    let r_thick = rad[2];
                    let yratio = rad[3];
                    let outer_sq = if r_cur > 0.0 { r_cur * r_cur } else { -1.0 };
                    let inner = (r_cur - r_thick).max(0.0);
                    let inner_sq = inner * inner;
                    let inv_r = if r_cur > 0.0 { 1.0 / r_cur } else { 0.0 };
                    let rim = r_thick / 3.0;
                    let rim2 = rim * 2.0;
                    let fade_mul = if *fading {
                        let fade_start = rad[1] / 3.0;
                        let denom = (rad[1] - fade_start).max(1e-6);
                        (1.0 - (r_cur - fade_start) / denom).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let band_mode = *banding;
                    let cx = center[0];
                    let cy = center[1];
                    for y in ys {
                        let fy = f64::from(y) + 0.5;
                        let wy = inv_d * fy + inv_ty;
                        if !(t..bot).contains(&wy) {
                            continue;
                        }
                        let dy = (fy - cy) * yratio;
                        let dy_sq = dy * dy;
                        let row_off = (y as usize * stride + x0 as usize) * 4;
                        let dst_row = &mut self.pixels[row_off..row_off + count * 4];
                        if (dy_sq > outer_sq || fade_mul <= 0.0) && normal_or_add {
                            continue;
                        }
                        for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                            let fx = f64::from(x0 + i as i32) + 0.5;
                            let dx = fx - cx;
                            let dist_sq = dx * dx + dy_sq;
                            if fade_mul <= 0.0 || dist_sq > outer_sq || dist_sq <= inner_sq {
                                if normal_or_add {
                                    continue;
                                }
                                if sep_one_zero {
                                    if d[3] != 0 {
                                        d[0] = rgba[0];
                                        d[1] = rgba[1];
                                        d[2] = rgba[2];
                                    }
                                    continue;
                                }
                                raster.write(d, [rgba[0], rgba[1], rgba[2], 0]);
                                continue;
                            }
                            let dist = dist_sq.sqrt();
                            let edge = (dist - (r_cur - r_thick)).max(0.0);
                            let perc = dist * inv_r;
                            let mut alph = 1.0f64;
                            if band_mode == 1 {
                                alph = perc;
                            } else if band_mode == 0 {
                                if edge > 0.0 {
                                    alph = 0.6;
                                }
                                if edge > rim {
                                    alph = 0.8;
                                }
                                if edge > rim2 {
                                    alph = 1.0;
                                }
                            } else if band_mode == 2 && edge > r_thick {
                                alph = 0.0;
                            }
                            let a_val = edge.min(1.0) * alph * fade_mul;
                            let out_a = (a_val.clamp(0.0, 1.0) * 255.0).round() as u8;
                            if sep_one_zero {
                                if out_a == 0 {
                                    if d[3] != 0 {
                                        d[0] = rgba[0];
                                        d[1] = rgba[1];
                                        d[2] = rgba[2];
                                    }
                                } else {
                                    let a32 = u32::from(out_a);
                                    d[0] = rgba[0];
                                    d[1] = rgba[1];
                                    d[2] = rgba[2];
                                    d[3] = div255(a32 * a32 + u32::from(d[3]) * (255 - a32));
                                }
                            } else {
                                raster.write(d, [rgba[0], rgba[1], rgba[2], out_a]);
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.rect_shaded.Ripple_fast", area_px);
                    return;
                }
            }
        }

        let inv_w = if (r - l).abs() > 1e-9 {
            1.0 / (r - l)
        } else {
            0.0
        };
        let inv_h = if (bot - t).abs() > 1e-9 {
            1.0 / (bot - t)
        } else {
            0.0
        };
        for y in ys {
            let fy = f64::from(y) + 0.5;
            for x in xs.clone() {
                let fx = f64::from(x) + 0.5;
                let [wx, wy] = self.projection.to_world([fx, fy]);
                if (l..r).contains(&wx) && (t..bot).contains(&wy) {
                    let base_alpha_test = raster.alpha_test && shader.alpha_tests_base();
                    if !(base_alpha_test && 255 <= raster.alpha_ref) {
                        if let Some(out) = shader.shade_pixel(ShadeInput {
                            base: [255, 255, 255, 255],
                            tint: rgba,
                            atlas_uv: [(wx - l) * inv_w, (wy - t) * inv_h],
                            frag_coord: [fx, fy],
                            world_pos: [wx, wy],
                            normal: [0.0, 0.0, 1.0],
                            base_img: None,
                            linear: raster.linear,
                        }) {
                            let off = (y as usize * stride + x as usize) * 4;
                            let mut write_raster = raster;
                            if base_alpha_test {
                                write_raster.alpha_test = false;
                            }
                            write_raster.write(&mut self.pixels[off..off + 4], out);
                        }
                    }
                }
            }
        }
        crate::profile::record(t_sh, "gfx.rect_shaded.gen", area_px);
    }

    pub fn circle(
        &mut self,
        center: [f64; 2],
        radius: f64,
        outline: bool,
        color: Color,
        alpha: f64,
    ) {
        self.circle_color(center, radius, outline, [color.rgba(alpha); 2]);
    }

    pub fn circle_color(
        &mut self,
        center: [f64; 2],
        radius: f64,
        outline: bool,
        colors: [[u8; 4]; 2],
    ) {
        if !radius.is_finite() || radius < 0.0 {
            return;
        }
        let outer = radius * radius;
        let inner = (radius - 1.0).max(0.0).powi(2);
        let [xs, ys] = self.device_rect([
            center[0] - radius,
            center[1] - radius,
            2.0 * radius,
            2.0 * radius,
        ]);
        let uniform = colors[0] == colors[1];
        let raster = self.raster;
        let normal_blend = raster.blend && raster.is_normal_blend();
        let add_blend = raster.blend && raster.is_add_blend();
        let multiply_blend =
            raster.blend && raster.factors == [1, 3, 1, 3] && raster.equations == [1, 1];
        let subtract_blend = raster.blend && raster.is_subtract_blend();
        let replace_blend =
            raster.blend && raster.factors == [2, 1, 2, 1] && raster.equations == [1, 1];
        if uniform && (normal_blend || add_blend) && colors[0][3] == 0 {
            return;
        }
        let full_mask = raster.color_mask == [true; 4];
        let rgb_only_mask = raster.color_mask == [true, true, true, false];
        if !outline
            && !raster.alpha_test
            && raster.fog.is_none()
            && (full_mask || rgb_only_mask)
            && (normal_blend
                || add_blend
                || multiply_blend
                || subtract_blend
                || replace_blend
                || !raster.blend)
        {
            if let Some([ia, id, itx, ity]) = self.projection.axis_aligned_inverse() {
                if ia != 0.0 && xs.start < xs.end && ys.start < ys.end {
                    let c0 = colors[0];
                    let c1 = colors[1];
                    let c0_a64 = u64::from(c0[3]);
                    let c0_sp = rgba_to_lanes(c0) * c0_a64;
                    let c0_inv = 255 - c0_a64;
                    let c0_add = [
                        div255(u32::from(c0[0]) * u32::from(c0[3])),
                        div255(u32::from(c0[1]) * u32::from(c0[3])),
                        div255(u32::from(c0[2]) * u32::from(c0[3])),
                        div255(u32::from(c0[3]) * u32::from(c0[3])),
                    ];
                    let stride = self.width as usize;
                    let inv_ia = 1.0 / ia;
                    let inv_r = (1.0 / radius.max(f64::EPSILON)) as f32;
                    let c0_f = [
                        f32::from(c0[0]),
                        f32::from(c0[1]),
                        f32::from(c0[2]),
                        f32::from(c0[3]),
                    ];
                    let dc_f = [
                        f32::from(c1[0]) - c0_f[0],
                        f32::from(c1[1]) - c0_f[1],
                        f32::from(c1[2]) - c0_f[2],
                        f32::from(c1[3]) - c0_f[3],
                    ];
                    let y_start = ys.start;
                    let ys_len = (ys.end - ys.start) as usize;
                    let circle_area = ((xs.end - xs.start) as usize).saturating_mul(ys_len);
                    let dst_raw = SendMutPixels {
                        ptr: self.pixels.as_mut_ptr(),
                        len: self.pixels.len(),
                    };
                    let process_rows = |r_start: usize, r_end: usize| {
                        for ri in r_start..r_end {
                            let y = y_start + ri as i32;
                            let v = (f64::from(y) + 0.5) * id + ity;
                            let dy2 = (v - center[1]).powi(2);
                            if dy2 > outer {
                                continue;
                            }
                            let half_dx = (outer - dy2).sqrt();
                            let x_a = (center[0] - half_dx - itx) * inv_ia - 0.5;
                            let x_b = (center[0] + half_dx - itx) * inv_ia - 0.5;
                            let (xf_lo, xf_hi) = if x_a <= x_b { (x_a, x_b) } else { (x_b, x_a) };
                            let mut x0 = (xf_lo.floor() as i32 - 1).max(xs.start);
                            let mut x1 = (xf_hi.ceil() as i32 + 2).min(xs.end);
                            while x0 < x1 {
                                let u = (f64::from(x0) + 0.5) * ia + itx;
                                if (u - center[0]).powi(2) + dy2 <= outer {
                                    break;
                                }
                                x0 += 1;
                            }
                            while x1 > x0 {
                                let u = (f64::from(x1 - 1) + 0.5) * ia + itx;
                                if (u - center[0]).powi(2) + dy2 <= outer {
                                    break;
                                }
                                x1 -= 1;
                            }
                            if x0 >= x1 {
                                continue;
                            }
                            let row_start = (y as usize * stride + x0 as usize) * 4;
                            // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                            let dst =
                                unsafe { dst_raw.row_slice_mut(row_start, (x1 - x0) as usize * 4) };
                            if uniform {
                                if !raster.blend || replace_blend || (normal_blend && c0[3] == 255)
                                {
                                    if full_mask {
                                        fill_rgba(dst, c0);
                                    } else {
                                        for d in dst.chunks_exact_mut(4) {
                                            d[0] = c0[0];
                                            d[1] = c0[1];
                                            d[2] = c0[2];
                                        }
                                    }
                                } else if normal_blend {
                                    for d in dst.chunks_exact_mut(4) {
                                        let old_a = d[3];
                                        blend_over_swar(d, c0_sp, c0_inv);
                                        if rgb_only_mask {
                                            d[3] = old_a;
                                        }
                                    }
                                } else if multiply_blend || subtract_blend {
                                    let mr = if subtract_blend {
                                        255 - u32::from(c0[0])
                                    } else {
                                        u32::from(c0[0])
                                    };
                                    let mg = if subtract_blend {
                                        255 - u32::from(c0[1])
                                    } else {
                                        u32::from(c0[1])
                                    };
                                    let mb = if subtract_blend {
                                        255 - u32::from(c0[2])
                                    } else {
                                        u32::from(c0[2])
                                    };
                                    let ma = if subtract_blend {
                                        255 - u32::from(c0[3])
                                    } else {
                                        u32::from(c0[3])
                                    };
                                    if mr == 0 && mg == 0 && mb == 0 && (!full_mask || ma == 0) {
                                        if full_mask {
                                            dst.fill(0);
                                        } else {
                                            for d in dst.chunks_exact_mut(4) {
                                                d[0] = 0;
                                                d[1] = 0;
                                                d[2] = 0;
                                            }
                                        }
                                    } else {
                                        for d in dst.chunks_exact_mut(4) {
                                            if d == [0, 0, 0, 0] {
                                                continue;
                                            }
                                            d[0] = div255(u32::from(d[0]) * mr);
                                            d[1] = div255(u32::from(d[1]) * mg);
                                            d[2] = div255(u32::from(d[2]) * mb);
                                            if full_mask {
                                                d[3] = div255(u32::from(d[3]) * ma);
                                            }
                                        }
                                    }
                                } else {
                                    for d in dst.chunks_exact_mut(4) {
                                        d[0] = d[0].saturating_add(c0_add[0]);
                                        d[1] = d[1].saturating_add(c0_add[1]);
                                        d[2] = d[2].saturating_add(c0_add[2]);
                                        if full_mask {
                                            d[3] = d[3].saturating_add(c0_add[3]);
                                        }
                                    }
                                }
                            } else {
                                let dy2_f = dy2 as f32;
                                let mut du = ((f64::from(x0) + 0.5) * ia + itx - center[0]) as f32;
                                let du_step = ia as f32;
                                if multiply_blend || subtract_blend {
                                    let (c0r0, c0g0, c0b0, c0a0) = if subtract_blend {
                                        (
                                            255.0 - c0_f[0],
                                            255.0 - c0_f[1],
                                            255.0 - c0_f[2],
                                            255.0 - c0_f[3],
                                        )
                                    } else {
                                        (c0_f[0], c0_f[1], c0_f[2], c0_f[3])
                                    };
                                    let (dcr0, dcg0, dcb0, dca0) = if subtract_blend {
                                        (-dc_f[0], -dc_f[1], -dc_f[2], -dc_f[3])
                                    } else {
                                        (dc_f[0], dc_f[1], dc_f[2], dc_f[3])
                                    };
                                    let mul_a = full_mask
                                        && !(c0[3] == c1[3]
                                            && ((subtract_blend && c0[3] == 0)
                                                || (!subtract_blend && c0[3] == 255)));
                                    if c0[0] == c0[1]
                                        && c0[1] == c0[2]
                                        && c1[0] == c1[1]
                                        && c1[1] == c1[2]
                                        && !mul_a
                                    {
                                        for d in dst.chunks_exact_mut(4) {
                                            if (d[0] | d[1] | d[2]) != 0 {
                                                let t = (du * du + dy2_f).sqrt() * inv_r;
                                                let m = ((c0r0 + dcr0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                d[0] = div255(u32::from(d[0]) * m);
                                                d[1] = div255(u32::from(d[1]) * m);
                                                d[2] = div255(u32::from(d[2]) * m);
                                            }
                                            du += du_step;
                                        }
                                    } else if !mul_a {
                                        for d in dst.chunks_exact_mut(4) {
                                            if (d[0] | d[1] | d[2]) != 0 {
                                                let t = (du * du + dy2_f).sqrt() * inv_r;
                                                let r = ((c0r0 + dcr0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                let g = ((c0g0 + dcg0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                let b = ((c0b0 + dcb0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                d[0] = div255(u32::from(d[0]) * r);
                                                d[1] = div255(u32::from(d[1]) * g);
                                                d[2] = div255(u32::from(d[2]) * b);
                                            }
                                            du += du_step;
                                        }
                                    } else {
                                        for d in dst.chunks_exact_mut(4) {
                                            if (d[0] | d[1] | d[2] | d[3]) != 0 {
                                                let t = (du * du + dy2_f).sqrt() * inv_r;
                                                let r = ((c0r0 + dcr0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                let g = ((c0g0 + dcg0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                let b = ((c0b0 + dcb0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                let a = ((c0a0 + dca0 * t).clamp(0.0, 255.0) + 0.5)
                                                    as u32;
                                                d[0] = div255(u32::from(d[0]) * r);
                                                d[1] = div255(u32::from(d[1]) * g);
                                                d[2] = div255(u32::from(d[2]) * b);
                                                d[3] = div255(u32::from(d[3]) * a);
                                            }
                                            du += du_step;
                                        }
                                    }
                                    continue;
                                }
                                for d in dst.chunks_exact_mut(4) {
                                    let t = (du * du + dy2_f).sqrt() * inv_r;
                                    let r = ((c0_f[0] + dc_f[0] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                    let g = ((c0_f[1] + dc_f[1] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                    let b = ((c0_f[2] + dc_f[2] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                    let a = ((c0_f[3] + dc_f[3] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                    if !raster.blend || (normal_blend && a == 255) {
                                        d[0] = r;
                                        d[1] = g;
                                        d[2] = b;
                                        if full_mask {
                                            d[3] = a;
                                        }
                                    } else if normal_blend {
                                        if a != 0 {
                                            let old_a = d[3];
                                            let a64 = u64::from(a);
                                            blend_over_swar(
                                                d,
                                                rgba_to_lanes([r, g, b, a]) * a64,
                                                255 - a64,
                                            );
                                            if rgb_only_mask {
                                                d[3] = old_a;
                                            }
                                        }
                                    } else if a != 0 {
                                        let a32 = u32::from(a);
                                        d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                        d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                        d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                        if full_mask {
                                            d[3] = d[3].saturating_add(div255(a32 * a32));
                                        }
                                    }
                                    du += du_step;
                                }
                            }
                        }
                    };
                    if circle_area >= 65_536 && ys_len >= 48 {
                        parallel_pool::parallel_for(ys_len, 24, &process_rows);
                    } else {
                        process_rows(0, ys_len);
                    }
                    return;
                }
            }
        }
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                let distance = (u - center[0]).powi(2) + (v - center[1]).powi(2);
                if distance <= outer && (!outline || distance >= inner) {
                    let rgba = if uniform {
                        colors[0]
                    } else {
                        let t = if outline {
                            1.0
                        } else {
                            distance.sqrt() / radius.max(f64::EPSILON)
                        };
                        weighted_color(&colors, [1.0 - t, t])
                    };
                    self.plot(x, y, rgba);
                }
            }
        }
    }

    pub fn ellipse_color(&mut self, a: [f64; 2], b: [f64; 2], outline: bool, colors: [[u8; 4]; 2]) {
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let rx = (r - l) * 0.5;
        let ry = (bot - t) * 0.5;
        if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
            return;
        }
        let cx = (l + r) * 0.5;
        let cy = (t + bot) * 0.5;
        let [xs, ys] = self.device_rect([l, t, r - l, bot - t]);
        let inv_rx = 1.0 / rx;
        let inv_ry = 1.0 / ry;
        let irx = (rx - 1.0).max(0.0);
        let iry = (ry - 1.0).max(0.0);
        let uniform = colors[0] == colors[1];
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                let dx = u - cx;
                let dy = v - cy;
                let d2 = (dx * inv_rx).powi(2) + (dy * inv_ry).powi(2);
                if d2 <= 1.0 {
                    let inside_inner =
                        irx > 0.0 && iry > 0.0 && (dx / irx).powi(2) + (dy / iry).powi(2) < 1.0;
                    if !outline || !inside_inner {
                        let rgba = if uniform {
                            colors[0]
                        } else {
                            let factor = if outline { 1.0 } else { d2.sqrt().min(1.0) };
                            weighted_color(&colors, [1.0 - factor, factor])
                        };
                        self.plot(x, y, rgba);
                    }
                }
            }
        }
    }

    pub fn roundrect_color(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        rx: f64,
        ry: f64,
        outline: bool,
        colors: [[u8; 4]; 2],
    ) {
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let w = r - l;
        let h = bot - t;
        if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let rx = rx.abs().min(w * 0.5);
        let ry = ry.abs().min(h * 0.5);
        let cx = (l + r) * 0.5;
        let cy = (t + bot) * 0.5;
        let [xs, ys] = self.device_rect([l, t, w, h]);
        let uniform = colors[0] == colors[1];
        let inside_rr = |u: f64, v: f64, inset: f64| -> bool {
            let il = l + inset;
            let it = t + inset;
            let ir = r - inset;
            let ib = bot - inset;
            if u < il || u > ir || v < it || v > ib {
                return false;
            }
            let crx = (rx - inset).max(0.0);
            let cry = (ry - inset).max(0.0);
            if crx <= 0.0 || cry <= 0.0 {
                return true;
            }
            let dx = if u < il + crx {
                (il + crx) - u
            } else if u > ir - crx {
                u - (ir - crx)
            } else {
                0.0
            };
            let dy = if v < it + cry {
                (it + cry) - v
            } else if v > ib - cry {
                v - (ib - cry)
            } else {
                0.0
            };
            (dx / crx).powi(2) + (dy / cry).powi(2) <= 1.0
        };
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                if inside_rr(u, v, 0.0) && (!outline || !inside_rr(u, v, 1.0)) {
                    let rgba = if uniform {
                        colors[0]
                    } else {
                        let tx = ((u - cx).abs() / (w * 0.5).max(f64::EPSILON)).min(1.0);
                        let ty = ((v - cy).abs() / (h * 0.5).max(f64::EPSILON)).min(1.0);
                        let factor = if outline { 1.0 } else { tx.max(ty) };
                        weighted_color(&colors, [1.0 - factor, factor])
                    };
                    self.plot(x, y, rgba);
                }
            }
        }
    }

    pub fn draw_primitives_shaded(
        &mut self,
        kind: i32,
        vertices: &[PrimitiveVertex],
        texture: Option<(ImageView<'_>, [f64; 4])>,
        shader: Option<&PreparedShader<'_>>,
    ) {
        match kind {
            1 => {
                for v in vertices {
                    let Some(p3) = self.project_3d(v.position) else {
                        continue;
                    };
                    let p = [p3[0], p3[1]];
                    let color = if let Some(sh) = shader {
                        let Some(c) = sh.shade_pixel(crate::shaders::ShadeInput {
                            base: [255, 255, 255, 255],
                            tint: v.color,
                            atlas_uv: v.uv,
                            frag_coord: p,
                            world_pos: [v.position[0], v.position[1]],
                            normal: v.normal,
                            base_img: texture.map(|(img, _)| img),
                            linear: self.raster.linear,
                        }) else {
                            continue;
                        };
                        c
                    } else {
                        v.color
                    };
                    self.plot(p[0].round() as i32, p[1].round() as i32, color);
                }
            }
            2 => {
                for pair in vertices.chunks_exact(2) {
                    self.line_color(
                        [pair[0].position[0], pair[0].position[1]],
                        [pair[1].position[0], pair[1].position[1]],
                        [pair[0].color, pair[1].color],
                    );
                }
            }
            3 => {
                for pair in vertices.windows(2) {
                    self.line_color(
                        [pair[0].position[0], pair[0].position[1]],
                        [pair[1].position[0], pair[1].position[1]],
                        [pair[0].color, pair[1].color],
                    );
                }
            }
            4 => {
                for tri in vertices.chunks_exact(3) {
                    self.draw_prim_triangle_shaded([tri[0], tri[1], tri[2]], texture, shader);
                }
            }
            5 => {
                for (i, tri) in vertices.windows(3).enumerate() {
                    let ordered = if i % 2 == 0 {
                        [tri[0], tri[1], tri[2]]
                    } else {
                        [tri[1], tri[0], tri[2]]
                    };
                    self.draw_prim_triangle_shaded(ordered, texture, shader);
                }
            }
            6 => {
                if vertices.len() >= 3 {
                    let first = vertices[0];
                    for pair in vertices[1..].windows(2) {
                        self.draw_prim_triangle_shaded([first, pair[0], pair[1]], texture, shader);
                    }
                }
            }
            _ => {}
        }
    }

    fn draw_prim_triangle_shaded(
        &mut self,
        mut verts: [PrimitiveVertex; 3],
        texture: Option<(ImageView<'_>, [f64; 4])>,
        shader: Option<&PreparedShader<'_>>,
    ) {
        if shader.is_none() {
            self.draw_prim_triangle(verts, texture);
            return;
        }
        let sh = shader.unwrap();
        let (Some(p0), Some(p1), Some(p2)) = (
            self.project_3d(verts[0].position),
            self.project_3d(verts[1].position),
            self.project_3d(verts[2].position),
        ) else {
            return;
        };
        let mut points = [[p0[0], p0[1]], [p1[0], p1[1]], [p2[0], p2[1]]];
        let mut zs = [p0[2], p1[2], p2[2]];
        let area = edge(points[0], points[1], points[2]);
        if !area.is_finite() || area == 0.0 {
            return;
        }
        if (self.raster.cullmode == 1 && area > 0.0) || (self.raster.cullmode == 2 && area < 0.0) {
            return;
        }
        if area < 0.0 {
            points.swap(1, 2);
            zs.swap(1, 2);
            verts.swap(1, 2);
        }
        if self.raster.ztest || self.raster.zwrite {
            self.ensure_depth_buffer();
        }
        let _ = zs;
        let inv_area = 1.0 / area.abs();
        let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_tri = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let sides = [
            (points[1], points[2]),
            (points[2], points[0]),
            (points[0], points[1]),
        ];
        let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
        let colors = verts.map(|v| v.color);
        let uniform = colors[0] == colors[1] && colors[1] == colors[2];
        let repeat = self.raster.repeat;
        let linear = self.raster.linear;
        let normal_blend = self.raster.blend && self.raster.is_normal_blend();
        let skip_transparent = normal_blend && !sh.needs_transparent_pixels();
        let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
        let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
        let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
        let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
        let stride = self.width as usize;
        let raster = self.raster;
        let inv_img = texture.map(|(img, _)| {
            (
                1.0 / (img.width.max(1) as f64),
                1.0 / (img.height.max(1) as f64),
            )
        });
        let count = (xs.end - xs.start) as usize;
        let x0 = xs.start;
        for y in ys {
            if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                let fy = f64::from(y) + 0.5;
                let f_lo = lo as f64;
                let mut adj = [
                    row_w[0] + f_lo * dw_dx[0],
                    row_w[1] + f_lo * dw_dx[1],
                    row_w[2] + f_lo * dw_dx[2],
                ];
                let row_base = y as usize * stride;
                for x in (x0 + lo as i32)..(x0 + hi as i32) {
                    if (adj[0] > 0.0 || (includes_edge[0] && adj[0] == 0.0))
                        && (adj[1] > 0.0 || (includes_edge[1] && adj[1] == 0.0))
                        && (adj[2] > 0.0 || (includes_edge[2] && adj[2] == 0.0))
                    {
                        let w = [adj[0] * inv_area, adj[1] * inv_area, adj[2] * inv_area];
                        let tint = if uniform {
                            colors[0]
                        } else {
                            weighted_color(&colors, w)
                        };
                        let world_pos = [
                            verts[0].position[0] * w[0]
                                + verts[1].position[0] * w[1]
                                + verts[2].position[0] * w[2],
                            verts[0].position[1] * w[0]
                                + verts[1].position[1] * w[1]
                                + verts[2].position[1] * w[2],
                        ];
                        let normal = [
                            verts[0].normal[0] * w[0]
                                + verts[1].normal[0] * w[1]
                                + verts[2].normal[0] * w[2],
                            verts[0].normal[1] * w[0]
                                + verts[1].normal[1] * w[1]
                                + verts[2].normal[1] * w[2],
                            verts[0].normal[2] * w[0]
                                + verts[1].normal[2] * w[1]
                                + verts[2].normal[2] * w[2],
                        ];
                        let (sample, atlas_uv, base_img) = if let Some((image, region)) = texture {
                            let [rx, ry, rw, rh] = region;
                            let mut u = verts[0].uv[0] * w[0]
                                + verts[1].uv[0] * w[1]
                                + verts[2].uv[0] * w[2];
                            let mut v = verts[0].uv[1] * w[0]
                                + verts[1].uv[1] * w[1]
                                + verts[2].uv[1] * w[2];
                            if repeat {
                                u = u.rem_euclid(1.0);
                                v = v.rem_euclid(1.0);
                            } else {
                                u = u.clamp(0.0, 1.0 - f64::EPSILON);
                                v = v.clamp(0.0, 1.0 - f64::EPSILON);
                            }
                            let sx = rx + u * rw;
                            let sy = ry + v * rh;
                            let Some(sample) = image.sample([sx, sy], region, linear) else {
                                adj[0] += dw_dx[0];
                                adj[1] += dw_dx[1];
                                adj[2] += dw_dx[2];
                                continue;
                            };
                            let (inv_w, inv_h) = inv_img.unwrap();
                            (sample, [sx * inv_w, sy * inv_h], Some(image))
                        } else {
                            let u = verts[0].uv[0] * w[0]
                                + verts[1].uv[0] * w[1]
                                + verts[2].uv[0] * w[2];
                            let v = verts[0].uv[1] * w[0]
                                + verts[1].uv[1] * w[1]
                                + verts[2].uv[1] * w[2];
                            ([255, 255, 255, 255], [u, v], None)
                        };
                        let base_alpha_test = raster.alpha_test && sh.alpha_tests_base();
                        if !(skip_transparent && sample[3] == 0)
                            && !(base_alpha_test && sample[3] <= raster.alpha_ref)
                        {
                            if let Some(rgba) = sh.shade_pixel(ShadeInput {
                                base: sample,
                                tint,
                                atlas_uv,
                                frag_coord: [f64::from(x) + 0.5, fy],
                                world_pos,
                                normal,
                                base_img,
                                linear,
                            }) {
                                let offset = (row_base + x as usize) * 4;
                                let mut write_raster = raster;
                                if base_alpha_test {
                                    write_raster.alpha_test = false;
                                }
                                write_raster.write(&mut self.pixels[offset..offset + 4], rgba);
                            }
                        }
                    }
                    adj[0] += dw_dx[0];
                    adj[1] += dw_dx[1];
                    adj[2] += dw_dx[2];
                }
            }
            row_w[0] += dw_dy[0];
            row_w[1] += dw_dy[1];
            row_w[2] += dw_dy[2];
        }
        crate::profile::record(t_tri, "gfx.prim_tri_shaded", area_px);
    }

    fn draw_prim_triangle(
        &mut self,
        mut verts: [PrimitiveVertex; 3],
        texture: Option<(ImageView<'_>, [f64; 4])>,
    ) {
        if texture.is_none()
            && self.matrix_mvp.is_none()
            && !self.raster.ztest
            && !self.raster.zwrite
            && self.raster.cullmode == 0
        {
            self.triangle(
                verts.map(|v| [v.position[0], v.position[1]]),
                verts.map(|v| v.color),
            );
            return;
        }
        let (Some(p0), Some(p1), Some(p2)) = (
            self.project_3d(verts[0].position),
            self.project_3d(verts[1].position),
            self.project_3d(verts[2].position),
        ) else {
            return;
        };
        let mut points = [[p0[0], p0[1]], [p1[0], p1[1]], [p2[0], p2[1]]];
        let mut zs = [p0[2], p1[2], p2[2]];
        let area = edge(points[0], points[1], points[2]);
        if !area.is_finite() || area == 0.0 {
            return;
        }
        if (self.raster.cullmode == 1 && area > 0.0) || (self.raster.cullmode == 2 && area < 0.0) {
            return;
        }
        if area < 0.0 {
            points.swap(1, 2);
            zs.swap(1, 2);
            verts.swap(1, 2);
        }
        if self.raster.ztest || self.raster.zwrite {
            self.ensure_depth_buffer();
        }
        let Some((image, region)) = texture else {
            let inv_area = 1.0 / area.abs();
            let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
            if xs.start >= xs.end || ys.start >= ys.end {
                return;
            }
            let sides = [
                (points[1], points[2]),
                (points[2], points[0]),
                (points[0], points[1]),
            ];
            let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
            let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
            let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
            let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
            let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
            let stride = self.width as usize;
            let raster = self.raster;
            let count = (xs.end - xs.start) as usize;
            let x0 = xs.start;
            for y in ys {
                if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                    let f_lo = lo as f64;
                    let mut adj = [
                        row_w[0] + f_lo * dw_dx[0],
                        row_w[1] + f_lo * dw_dx[1],
                        row_w[2] + f_lo * dw_dx[2],
                    ];
                    let row_base = y as usize * stride;
                    for x in (x0 + lo as i32)..(x0 + hi as i32) {
                        if (adj[0] > 0.0 || (includes_edge[0] && adj[0] == 0.0))
                            && (adj[1] > 0.0 || (includes_edge[1] && adj[1] == 0.0))
                            && (adj[2] > 0.0 || (includes_edge[2] && adj[2] == 0.0))
                        {
                            let w = [adj[0] * inv_area, adj[1] * inv_area, adj[2] * inv_area];
                            let idx = row_base + x as usize;
                            let z = (zs[0] * w[0] + zs[1] * w[1] + zs[2] * w[2]) as f32;
                            if raster.ztest
                                && idx < self.depth_buffer.len()
                                && z > self.depth_buffer[idx]
                            {
                                adj[0] += dw_dx[0];
                                adj[1] += dw_dx[1];
                                adj[2] += dw_dx[2];
                                continue;
                            }
                            if raster.zwrite && idx < self.depth_buffer.len() {
                                self.depth_buffer[idx] = z;
                            }
                            let c = [
                                (f64::from(verts[0].color[0]) * w[0]
                                    + f64::from(verts[1].color[0]) * w[1]
                                    + f64::from(verts[2].color[0]) * w[2])
                                    .round()
                                    .clamp(0.0, 255.0) as u8,
                                (f64::from(verts[0].color[1]) * w[0]
                                    + f64::from(verts[1].color[1]) * w[1]
                                    + f64::from(verts[2].color[1]) * w[2])
                                    .round()
                                    .clamp(0.0, 255.0) as u8,
                                (f64::from(verts[0].color[2]) * w[0]
                                    + f64::from(verts[1].color[2]) * w[1]
                                    + f64::from(verts[2].color[2]) * w[2])
                                    .round()
                                    .clamp(0.0, 255.0) as u8,
                                (f64::from(verts[0].color[3]) * w[0]
                                    + f64::from(verts[1].color[3]) * w[1]
                                    + f64::from(verts[2].color[3]) * w[2])
                                    .round()
                                    .clamp(0.0, 255.0) as u8,
                            ];
                            let off = idx * 4;
                            raster.write(&mut self.pixels[off..off + 4], c);
                        }
                        adj[0] += dw_dx[0];
                        adj[1] += dw_dx[1];
                        adj[2] += dw_dx[2];
                    }
                }
                row_w[0] += dw_dy[0];
                row_w[1] += dw_dy[1];
                row_w[2] += dw_dy[2];
            }
            return;
        };
        let inv_area = 1.0 / area.abs();
        let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_tri = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let sides = [
            (points[1], points[2]),
            (points[2], points[0]),
            (points[0], points[1]),
        ];
        let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
        let colors = verts.map(|v| v.color);
        let uniform = colors[0] == colors[1] && colors[1] == colors[2];
        let untinted = uniform && colors[0] == [255, 255, 255, 255];
        let repeat = self.raster.repeat;
        let linear = self.raster.linear;
        let [rx, ry, rw, rh] = region;
        let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
        let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
        let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
        let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
        let stride = self.width as usize;
        let raster = self.raster;
        let normal_blend = raster.blend && raster.is_normal_blend();
        let img_w_f = image.width as f64;
        let img_h_f = image.height as f64;
        let x_min = rx.floor().max(0.0) as usize;
        let x_max = ((rx + rw).ceil() as usize)
            .saturating_sub(1)
            .min(image.width.saturating_sub(1));
        let y_min = ry.floor().max(0.0) as usize;
        let y_max = ((ry + rh).ceil() as usize)
            .saturating_sub(1)
            .min(image.height.saturating_sub(1));
        let nearest_valid =
            !linear && image.width > 0 && image.height > 0 && x_min <= x_max && y_min <= y_max;
        let count = (xs.end - xs.start) as usize;
        let x0 = xs.start;
        for y in ys {
            if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                let f_lo = lo as f64;
                let mut adj = [
                    row_w[0] + f_lo * dw_dx[0],
                    row_w[1] + f_lo * dw_dx[1],
                    row_w[2] + f_lo * dw_dx[2],
                ];
                let row_base = y as usize * stride;
                for x in (x0 + lo as i32)..(x0 + hi as i32) {
                    if (adj[0] > 0.0 || (includes_edge[0] && adj[0] == 0.0))
                        && (adj[1] > 0.0 || (includes_edge[1] && adj[1] == 0.0))
                        && (adj[2] > 0.0 || (includes_edge[2] && adj[2] == 0.0))
                    {
                        let w = [adj[0] * inv_area, adj[1] * inv_area, adj[2] * inv_area];
                        let px_idx = row_base + x as usize;
                        if raster.ztest || raster.zwrite {
                            let z = (zs[0] * w[0] + zs[1] * w[1] + zs[2] * w[2]) as f32;
                            if raster.ztest
                                && px_idx < self.depth_buffer.len()
                                && z > self.depth_buffer[px_idx]
                            {
                                adj[0] += dw_dx[0];
                                adj[1] += dw_dx[1];
                                adj[2] += dw_dx[2];
                                continue;
                            }
                            if raster.zwrite && px_idx < self.depth_buffer.len() {
                                self.depth_buffer[px_idx] = z;
                            }
                        }
                        let mut u =
                            verts[0].uv[0] * w[0] + verts[1].uv[0] * w[1] + verts[2].uv[0] * w[2];
                        let mut v =
                            verts[0].uv[1] * w[0] + verts[1].uv[1] * w[1] + verts[2].uv[1] * w[2];
                        if repeat {
                            u = u.rem_euclid(1.0);
                            v = v.rem_euclid(1.0);
                        } else {
                            u = u.clamp(0.0, 1.0 - f64::EPSILON);
                            v = v.clamp(0.0, 1.0 - f64::EPSILON);
                        }
                        let sx_p = rx + u * rw;
                        let sy_p = ry + v * rh;
                        let sample_opt = if nearest_valid {
                            if sx_p >= 0.0 && sy_p >= 0.0 && sx_p < img_w_f && sy_p < img_h_f {
                                Some(image.pixel(
                                    (sx_p as usize).clamp(x_min, x_max),
                                    (sy_p as usize).clamp(y_min, y_max),
                                ))
                            } else {
                                None
                            }
                        } else {
                            image.sample([sx_p, sy_p], region, linear)
                        };
                        if let Some(sample) = sample_opt {
                            if !(normal_blend && sample[3] == 0) {
                                let rgba = if untinted {
                                    sample
                                } else {
                                    let tint = if uniform {
                                        colors[0]
                                    } else {
                                        weighted_color(&colors, w)
                                    };
                                    [
                                        div255(u32::from(sample[0]) * u32::from(tint[0])),
                                        div255(u32::from(sample[1]) * u32::from(tint[1])),
                                        div255(u32::from(sample[2]) * u32::from(tint[2])),
                                        div255(u32::from(sample[3]) * u32::from(tint[3])),
                                    ]
                                };
                                let offset = (row_base + x as usize) * 4;
                                raster.write(&mut self.pixels[offset..offset + 4], rgba);
                            }
                        }
                    }
                    adj[0] += dw_dx[0];
                    adj[1] += dw_dx[1];
                    adj[2] += dw_dx[2];
                }
            }
            row_w[0] += dw_dy[0];
            row_w[1] += dw_dy[1];
            row_w[2] += dw_dy[2];
        }
        crate::profile::record(t_tri, "gfx.prim_tri_unshaded", area_px);
    }
}

#[inline]
pub(super) fn fill_rgba(dst: &mut [u8], rgba: [u8; 4]) {
    if rgba[0] == rgba[1] && rgba[1] == rgba[2] && rgba[2] == rgba[3] {
        dst.fill(rgba[0]);
        return;
    }
    let pair = [
        rgba[0], rgba[1], rgba[2], rgba[3], rgba[0], rgba[1], rgba[2], rgba[3],
    ];
    let mut chunks = dst.chunks_exact_mut(8);
    for c in &mut chunks {
        c.copy_from_slice(&pair);
    }
    for px in chunks.into_remainder().chunks_exact_mut(4) {
        px.copy_from_slice(&rgba);
    }
}

#[inline(always)]
pub(super) fn edge([ax, ay]: [f64; 2], [bx, by]: [f64; 2], [x, y]: [f64; 2]) -> f64 {
    (bx - ax) * (y - ay) - (by - ay) * (x - ax)
}

/// Computes a conservative `[lo, hi)` x-offset range within `0..count` where a triangle's
/// three linear edge functions `row_w[k] + dx * dw_dx[k]` can all be inside the triangle.
/// Keeps a 1-pixel safety margin so exact boundary tests inside the loop stay bit-identical.
#[inline]
pub(super) fn clip_triangle_span(
    row_w: [f64; 3],
    dw_dx: [f64; 3],
    includes_edge: [bool; 3],
    count: usize,
) -> Option<(usize, usize)> {
    if count == 0 {
        return None;
    }
    let count_f = count as f64;
    let mut lo = 0isize;
    let mut hi = count as isize;
    for k in 0..3 {
        let w0 = row_w[k];
        let d = dw_dx[k];
        if d == 0.0 {
            if w0 < 0.0 || (!includes_edge[k] && w0 == 0.0) {
                return None;
            }
        } else if d > 0.0 {
            let t = -w0 / d;
            if t > count_f + 1.0 {
                return None;
            }
            if t > 1.0 {
                let ilo = (t.floor() as isize - 1).max(0);
                if ilo > lo {
                    lo = ilo;
                }
            }
        } else {
            let t = -w0 / d;
            if t < -1.0 {
                return None;
            }
            if t < count_f {
                let ihi = (t.ceil() as isize + 1).min(count as isize);
                if ihi < hi {
                    hi = ihi;
                }
            }
        }
        if lo >= hi {
            return None;
        }
    }
    Some((lo as usize, hi as usize))
}

/// Computes a conservative `[lo, hi)` x-offset range within `0..count` where affine local
/// coordinates `0.0 <= row_lx + dx * dlx_dx < dw` and `0.0 <= row_ly + dx * dly_dx < dh`.
#[inline]
pub(super) fn clip_affine_span(
    row_lx: f64,
    dlx_dx: f64,
    dw: f64,
    row_ly: f64,
    dly_dx: f64,
    dh: f64,
    count: usize,
) -> Option<(usize, usize)> {
    if count == 0 {
        return None;
    }
    let count_f = count as f64;
    let mut lo = 0isize;
    let mut hi = count as isize;
    for (v0, dv, limit) in [(row_lx, dlx_dx, dw), (row_ly, dly_dx, dh)] {
        if dv == 0.0 {
            if v0 < 0.0 || v0 >= limit {
                return None;
            }
        } else {
            let t0 = -v0 / dv;
            let t1 = (limit - v0) / dv;
            let (t_min, t_max) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            if t_max < -1.0 || t_min > count_f + 1.0 {
                return None;
            }
            if t_min > 1.0 {
                let ilo = (t_min.floor() as isize - 1).max(0);
                if ilo > lo {
                    lo = ilo;
                }
            }
            if t_max < count_f {
                let ihi = (t_max.ceil() as isize + 1).min(count as isize);
                if ihi < hi {
                    hi = ihi;
                }
            }
        }
        if lo >= hi {
            return None;
        }
    }
    Some((lo as usize, hi as usize))
}

#[inline]
pub(super) fn weighted_color<const N: usize>(colors: &[[u8; 4]; N], weights: [f64; N]) -> [u8; 4] {
    if colors.iter().all(|&c| c == colors[0]) {
        return colors[0];
    }
    std::array::from_fn(|c| {
        colors
            .iter()
            .zip(weights)
            .map(|(rgba, w)| f64::from(rgba[c]) * w)
            .sum::<f64>()
            .round() as u8
    })
}

#[inline]
pub(super) fn bounds(points: [[f64; 2]; 4]) -> ([f64; 2], [f64; 2]) {
    let min_x = points[0][0]
        .min(points[1][0])
        .min(points[2][0])
        .min(points[3][0]);
    let min_y = points[0][1]
        .min(points[1][1])
        .min(points[2][1])
        .min(points[3][1]);
    let max_x = points[0][0]
        .max(points[1][0])
        .max(points[2][0])
        .max(points[3][0]);
    let max_y = points[0][1]
        .max(points[1][1])
        .max(points[2][1])
        .max(points[3][1]);
    ([min_x, min_y], [max_x, max_y])
}

pub(super) fn pixel_count(width: u32, height: u32) -> Result<usize> {
    let count = u64::from(width) * u64::from(height);
    if count == 0 || count > 32 * 1024 * 1024 {
        return Err(Error::new(format!(
            "unsupported image dimensions {width}×{height}"
        )));
    }
    Ok(count as usize)
}

#[inline]
pub(super) fn mul_mat4_f64(a: [f64; 16], b: [f64; 16]) -> [f64; 16] {
    let mut out = [0.0f64; 16];
    for col in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[col * 4 + k];
            }
            out[col * 4 + row] = sum;
        }
    }
    out
}
