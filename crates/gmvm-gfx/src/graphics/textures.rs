use super::canvas_draw::pixel_count;
use super::*;

#[derive(Clone, Copy)]
pub struct ImageView<'a> {
    pub width: usize,
    pub height: usize,
    pub rgba: &'a [u8],
}

impl ImageView<'_> {
    #[inline(always)]
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let at = (y * self.width + x) * 4;
        [
            self.rgba[at],
            self.rgba[at + 1],
            self.rgba[at + 2],
            self.rgba[at + 3],
        ]
    }

    #[inline]
    pub fn sample(
        &self,
        [x, y]: [f64; 2],
        [sx, sy, w, h]: [f64; 4],
        linear: bool,
    ) -> Option<[u8; 4]> {
        if x < 0.0 || y < 0.0 || x >= self.width as f64 || y >= self.height as f64 {
            return None;
        }
        if !linear {
            let x_min = sx.floor().max(0.0) as usize;
            let x_max = ((sx + w).ceil() as usize)
                .saturating_sub(1)
                .min(self.width - 1);
            let y_min = sy.floor().max(0.0) as usize;
            let y_max = ((sy + h).ceil() as usize)
                .saturating_sub(1)
                .min(self.height - 1);
            if x_min > x_max || y_min > y_max {
                return None;
            }
            return Some(self.pixel(
                (x as usize).clamp(x_min, x_max),
                (y as usize).clamp(y_min, y_max),
            ));
        }
        let neighbors = |point: f64, start: f64, size: f64, limit: usize| {
            let left = (point - 0.5).floor();
            let min = start.floor().max(0.0) as usize;
            let max = ((start + size).ceil() as usize)
                .saturating_sub(1)
                .min(limit - 1);
            let clamp = |offset: f64| {
                if offset < 0.0 {
                    min
                } else {
                    (offset as usize).max(min).min(max)
                }
            };
            (clamp(left), clamp(left + 1.0), point - 0.5 - left)
        };
        let (x0, x1, tx) = neighbors(x, sx, w, self.width);
        let (y0, y1, ty) = neighbors(y, sy, h, self.height);
        let a = self.pixel(x0, y0);
        let b = self.pixel(x1, y0);
        let c = self.pixel(x0, y1);
        let d = self.pixel(x1, y1);
        let tx = tx as f32;
        let ty = ty as f32;
        Some(std::array::from_fn(|i| {
            let top = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * tx;
            let bot = f32::from(c[i]) + (f32::from(d[i]) - f32::from(c[i])) * tx;
            (top + (bot - top) * ty).round() as u8
        }))
    }
}

pub(super) struct Image {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) rgba: Vec<u8>,
}

pub(super) struct Texture {
    pub(super) encoded: Vec<u8>,
    pub(super) decoded: OnceLock<Result<Image>>,
}

impl Texture {
    #[inline]
    pub(super) fn image(&self) -> Result<&Image> {
        self.decoded
            .get_or_init(|| decode_texture(&self.encoded))
            .as_ref()
            .map_err(Clone::clone)
    }
}

pub(super) fn decode_texture(encoded: &[u8]) -> Result<Image> {
    if encoded.starts_with(PNG_SIGNATURE) {
        return decode_png(encoded);
    }
    if encoded.starts_with(b"fioq") {
        return decode_gm_qoi(encoded);
    }
    if encoded.starts_with(b"2zoq") {
        let offset = [8, 12]
            .into_iter()
            .find(|&offset| encoded.get(offset..offset + 3) == Some(b"BZh"))
            .ok_or_else(|| Error::new("invalid BZip2 texture header"))?;
        let mut data = Vec::new();
        bzip2::read::BzDecoder::new(&encoded[offset..])
            .take(170 * 1024 * 1024)
            .read_to_end(&mut data)?;
        return decode_gm_qoi(&data);
    }
    Err(Error::new("unsupported embedded texture encoding"))
}

pub(super) fn decode_gm_qoi(encoded: &[u8]) -> Result<Image> {
    if encoded.len() < 12 || &encoded[..4] != b"fioq" {
        return Err(Error::new("invalid GameMaker QOI signature"));
    }
    let width = u32::from(u16::from_le_bytes([encoded[4], encoded[5]]));
    let height = u32::from(u16::from_le_bytes([encoded[6], encoded[7]]));
    let count = pixel_count(width, height)?;
    let length = u32::from_le_bytes(encoded[8..12].try_into().unwrap()) as usize;
    let stream = encoded
        .get(12..12 + length)
        .ok_or_else(|| Error::new("truncated GameMaker QOI stream"))?;
    let mut pos = 0usize;
    let total_bytes = count * 4;
    let mut rgba = vec![0_u8; total_bytes];
    let mut out = 0usize;
    let mut pixel = [0_u8, 0, 0, 255];
    let mut cache = [[0_u8; 4]; 64];
    #[inline(always)]
    fn signed(bits: u32, size: u32) -> u8 {
        let shift = 32 - size;
        ((((bits << shift) as i32) >> shift) & 255) as u8
    }
    while out < total_bytes {
        if pos >= stream.len() {
            return Err(Error::new("truncated GameMaker QOI data"));
        }
        let code = stream[pos];
        pos += 1;
        let repeat = match code {
            0x00..=0x3f => {
                pixel = cache[code as usize];
                1
            }
            0x40..=0x5f => usize::from(code & 31) + 1,
            0x60..=0x7f => {
                if pos >= stream.len() {
                    return Err(Error::new("truncated GameMaker QOI run"));
                }
                let b = stream[pos];
                pos += 1;
                ((usize::from(code & 31) << 8) | usize::from(b)) + 33
            }
            0x80..=0xbf => {
                let bits = u32::from(code);
                pixel[0] = pixel[0].wrapping_add(signed(bits >> 4, 2));
                pixel[1] = pixel[1].wrapping_add(signed(bits >> 2, 2));
                pixel[2] = pixel[2].wrapping_add(signed(bits, 2));
                1
            }
            0xc0..=0xdf => {
                if pos >= stream.len() {
                    return Err(Error::new("truncated GameMaker QOI diff"));
                }
                let bits = (u32::from(code) << 8) | u32::from(stream[pos]);
                pos += 1;
                pixel[0] = pixel[0].wrapping_add(signed(bits >> 8, 5));
                pixel[1] = pixel[1].wrapping_add(signed(bits >> 4, 4));
                pixel[2] = pixel[2].wrapping_add(signed(bits, 4));
                1
            }
            0xe0..=0xef => {
                if pos + 2 > stream.len() {
                    return Err(Error::new("truncated GameMaker QOI diff"));
                }
                let bits = (u32::from(code) << 16)
                    | (u32::from(stream[pos]) << 8)
                    | u32::from(stream[pos + 1]);
                pos += 2;
                pixel[0] = pixel[0].wrapping_add(signed(bits >> 15, 5));
                pixel[1] = pixel[1].wrapping_add(signed(bits >> 10, 5));
                pixel[2] = pixel[2].wrapping_add(signed(bits >> 5, 5));
                pixel[3] = pixel[3].wrapping_add(signed(bits, 5));
                1
            }
            _ => {
                for (channel, value) in pixel.iter_mut().enumerate() {
                    if code & (8 >> channel) != 0 {
                        if pos >= stream.len() {
                            return Err(Error::new("truncated GameMaker QOI literal"));
                        }
                        *value = stream[pos];
                        pos += 1;
                    }
                }
                1
            }
        };
        let bytes_needed = repeat * 4;
        if bytes_needed > total_bytes - out {
            return Err(Error::new("GameMaker QOI run exceeds image dimensions"));
        }
        cache[usize::from((pixel[0] ^ pixel[1] ^ pixel[2] ^ pixel[3]) & 63)] = pixel;
        if repeat == 1 {
            rgba[out..out + 4].copy_from_slice(&pixel);
            out += 4;
        } else {
            fill_rgba(&mut rgba[out..out + bytes_needed], pixel);
            out += bytes_needed;
        }
    }
    Ok(Image {
        width: width as usize,
        height: height as usize,
        rgba,
    })
}

pub(super) fn decode_png(encoded: &[u8]) -> Result<Image> {
    let mut decoder = png::Decoder::new(encoded);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|err| Error::new(err.to_string()))?;
    let count = pixel_count(reader.info().width, reader.info().height)?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|err| Error::new(err.to_string()))?;
    let rgba = if info.color_type == png::ColorType::Rgba {
        buffer.truncate(count * 4);
        buffer
    } else {
        let mut rgba = Vec::with_capacity(count * 4);
        for p in buffer[..info.buffer_size()].chunks_exact(info.color_type.samples()) {
            rgba.extend_from_slice(&match info.color_type {
                png::ColorType::Rgb => [p[0], p[1], p[2], 255],
                png::ColorType::GrayscaleAlpha => [p[0], p[0], p[0], p[1]],
                png::ColorType::Grayscale => [p[0], p[0], p[0], 255],
                _ => return Err(Error::new("invalid normalized PNG")),
            });
        }
        rgba
    };
    Ok(Image {
        width: info.width as usize,
        height: info.height as usize,
        rgba,
    })
}

/// Extract the primary application icon (`RT_GROUP_ICON` -> `RT_ICON`) from a Windows PE `.exe`.
pub fn decode_pe_icon(pe: &[u8]) -> Option<Canvas> {
    let u16_at = |off: usize| -> Option<u16> {
        Some(u16::from_le_bytes(pe.get(off..off + 2)?.try_into().ok()?))
    };
    let u32_at = |off: usize| -> Option<u32> {
        Some(u32::from_le_bytes(pe.get(off..off + 4)?.try_into().ok()?))
    };
    if pe.get(0..2) != Some(b"MZ") {
        return None;
    }
    let pe_off = u32_at(0x3c)? as usize;
    if pe.get(pe_off..pe_off + 4) != Some(b"PE\0\0") {
        return None;
    }
    let num_sec = usize::from(u16_at(pe_off + 6)?);
    let opt_sz = usize::from(u16_at(pe_off + 20)?);
    let magic = u16_at(pe_off + 24)?;
    let dd_off = pe_off + 24 + if magic == 0x20b { 112 } else { 96 };
    let rsrc_rva = u32_at(dd_off + 16)?;
    if rsrc_rva == 0 {
        return None;
    }
    let sec_off = pe_off + 24 + opt_sz;
    let mut secs = Vec::with_capacity(num_sec);
    for i in 0..num_sec {
        let s = sec_off + i * 40;
        let vsz = u32_at(s + 8)?;
        let vrva = u32_at(s + 12)?;
        let rsz = u32_at(s + 16)?;
        let rptr = u32_at(s + 20)?;
        secs.push((vrva, vsz.max(rsz), rptr));
    }
    let rva2off = |rva: u32| -> Option<usize> {
        for &(vrva, span, rptr) in &secs {
            if rva >= vrva && rva < vrva.saturating_add(span) {
                return Some((rptr + (rva - vrva)) as usize);
            }
        }
        None
    };
    let rsrc_base = rva2off(rsrc_rva)?;
    let list_dir = |off: usize| -> Option<Vec<(u32, u32)>> {
        let named = usize::from(u16_at(off + 12)?);
        let ided = usize::from(u16_at(off + 14)?);
        let mut out = Vec::with_capacity(named + ided);
        for i in 0..named + ided {
            let eid = u32_at(off + 16 + i * 8)?;
            let sub = u32_at(off + 20 + i * 8)?;
            out.push((eid, sub));
        }
        Some(out)
    };
    let mut icon_blobs: std::collections::BTreeMap<u16, &[u8]> = std::collections::BTreeMap::new();
    let mut group_icon_ids: Vec<(u32, u16)> = Vec::new();
    for (rtype, rsub) in list_dir(rsrc_base)? {
        if rtype != 3 && rtype != 14 {
            continue;
        }
        if (rsub & 0x8000_0000) == 0 {
            continue;
        }
        for (nid, nsub) in list_dir(rsrc_base + (rsub & 0x7fff_ffff) as usize)? {
            if (nsub & 0x8000_0000) == 0 {
                continue;
            }
            for (_, lsub) in list_dir(rsrc_base + (nsub & 0x7fff_ffff) as usize)? {
                let data_entry = rsrc_base + (lsub & 0x7fff_ffff) as usize;
                let drva = u32_at(data_entry)?;
                let dsz = u32_at(data_entry + 4)? as usize;
                let doff = rva2off(drva)?;
                let blob = pe.get(doff..doff + dsz)?;
                if rtype == 3 {
                    icon_blobs.insert(nid as u16, blob);
                } else if rtype == 14 && blob.len() >= 6 {
                    let count = usize::from(u16::from_le_bytes([blob[4], blob[5]]));
                    for k in 0..count {
                        let e = 6 + k * 14;
                        if e + 14 > blob.len() {
                            break;
                        }
                        let w = if blob[e] == 0 {
                            256u32
                        } else {
                            u32::from(blob[e])
                        };
                        let bpp = u32::from(u16::from_le_bytes([blob[e + 6], blob[e + 7]]));
                        let iid = u16::from_le_bytes([blob[e + 12], blob[e + 13]]);
                        // Prefer 32bpp icons up to 128-256px
                        let score = w.min(256) * 64 + bpp;
                        group_icon_ids.push((score, iid));
                    }
                }
            }
        }
    }
    group_icon_ids.sort_by_key(|item| std::cmp::Reverse(item.0));
    for (_, iid) in group_icon_ids {
        let Some(&blob) = icon_blobs.get(&iid) else {
            continue;
        };
        if let Some(canvas) = decode_ico_blob(blob) {
            return Some(canvas);
        }
    }
    None
}

fn decode_ico_blob(blob: &[u8]) -> Option<Canvas> {
    if blob.starts_with(PNG_SIGNATURE) {
        let img = decode_texture(blob).ok()?;
        let mut canvas = Canvas::new(img.width as u32, img.height as u32).ok()?;
        canvas.pixels_mut().copy_from_slice(&img.rgba);
        return Some(canvas);
    }
    if blob.len() < 40 {
        return None;
    }
    let bih_sz = u32::from_le_bytes(blob[0..4].try_into().ok()?) as usize;
    let bw = i32::from_le_bytes(blob[4..8].try_into().ok()?).unsigned_abs();
    let bh2 = i32::from_le_bytes(blob[8..12].try_into().ok()?);
    let top_down = bh2 < 0;
    let bh = (bh2.unsigned_abs() / 2).max(1);
    let bpp = u16::from_le_bytes(blob[14..16].try_into().ok()?);
    let comp = u32::from_le_bytes(blob[16..20].try_into().ok()?);
    if comp != 0 || bw == 0 || bw > 512 || bh > 512 || bih_sz < 40 || bih_sz > blob.len() {
        return None;
    }
    let mut canvas = Canvas::new(bw, bh).ok()?;
    let px_data = &blob[bih_sz..];
    match bpp {
        32 => {
            let stride = bw as usize * 4;
            if px_data.len() < stride * bh as usize {
                return None;
            }
            let mask_off = stride * bh as usize;
            let mask_stride = (bw as usize).div_ceil(32) * 4;
            let has_mask = px_data.len() >= mask_off + mask_stride * bh as usize;
            let mut any_alpha = false;
            for y in 0..bh as usize {
                let sy = if top_down { y } else { bh as usize - 1 - y };
                let row = &px_data[sy * stride..(sy + 1) * stride];
                let dst = &mut canvas.pixels_mut()[y * stride..(y + 1) * stride];
                for x in 0..bw as usize {
                    let b = row[x * 4];
                    let g = row[x * 4 + 1];
                    let r = row[x * 4 + 2];
                    let a = row[x * 4 + 3];
                    if a != 0 {
                        any_alpha = true;
                    }
                    dst[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, a]);
                }
            }
            if !any_alpha && has_mask {
                for y in 0..bh as usize {
                    let sy = if top_down { y } else { bh as usize - 1 - y };
                    let mrow = &px_data[mask_off + sy * mask_stride..];
                    let dst = &mut canvas.pixels_mut()[y * stride..(y + 1) * stride];
                    for x in 0..bw as usize {
                        let bit = (mrow[x / 8] >> (7 - (x % 8))) & 1;
                        dst[x * 4 + 3] = if bit == 0 { 255 } else { 0 };
                    }
                }
            }
            Some(canvas)
        }
        24 => {
            let stride = (bw as usize * 3).div_ceil(4) * 4;
            let mask_off = stride * bh as usize;
            if px_data.len() < mask_off {
                return None;
            }
            let mask_stride = (bw as usize).div_ceil(32) * 4;
            let has_mask = px_data.len() >= mask_off + mask_stride * bh as usize;
            for y in 0..bh as usize {
                let sy = if top_down { y } else { bh as usize - 1 - y };
                let row = &px_data[sy * stride..];
                let mrow = has_mask.then(|| &px_data[mask_off + sy * mask_stride..]);
                let dst = &mut canvas.pixels_mut()[y * bw as usize * 4..(y + 1) * bw as usize * 4];
                for x in 0..bw as usize {
                    let b = row[x * 3];
                    let g = row[x * 3 + 1];
                    let r = row[x * 3 + 2];
                    let a = match mrow {
                        Some(m) if ((m[x / 8] >> (7 - (x % 8))) & 1) != 0 => 0,
                        _ => 255,
                    };
                    dst[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, a]);
                }
            }
            Some(canvas)
        }
        _ => None,
    }
}
