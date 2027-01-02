use super::textures::{Image, Texture};
use super::*;

#[derive(Clone, Copy)]
pub struct PageItem {
    pub source: [f64; 4],
    pub target: [f64; 4],
    pub texture: usize,
}

#[derive(Clone, Debug)]
pub struct NineSlice {
    pub enabled: bool,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub tilemode: [i32; 5],
}

impl Default for NineSlice {
    fn default() -> Self {
        Self {
            enabled: false,
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            tilemode: [0; 5],
        }
    }
}

#[derive(Debug)]
pub struct Sprite {
    pub name: Arc<str>,
    pub size: [u32; 2],
    pub bounds: [i32; 4],
    pub bbox_mode: u32,
    pub sep_masks: u32,
    pub masks: Vec<Vec<u8>>,
    pub origin: [f64; 2],
    pub speed: Option<(f64, bool)>,
    pub frames: Vec<usize>,
    pub nineslice: Option<NineSlice>,
    special: bool,
}

#[derive(Clone)]
pub struct SpriteDraw {
    pub id: i32,
    pub frame: f64,
    pub position: [f64; 2],
    pub scale: [f64; 2],
    pub angle: f64,
    pub blend: Color,
    pub alpha: f64,
    pub gradient: Option<Gradient>,
}

#[derive(Default)]
pub struct Graphics {
    pub sprites: Vec<Option<Sprite>>,
    dynamic_sprites: FxHashMap<i32, Vec<Canvas>>,
    pub fonts: Vec<Option<crate::fonts::Font>>,
    pub pages: FxHashMap<usize, PageItem>,
    textures: Vec<Option<Texture>>,
    pub backgrounds: Vec<Background>,
    pub texture_groups: std::collections::BTreeMap<Arc<str>, Vec<i32>>,
}

pub struct Background {
    pub page: usize,
    pub tile_size: [u32; 2],
    pub separation: [u32; 2],
    pub border: [u32; 2],
    pub columns: u32,
    pub frames: u32,
    pub tiles: Vec<u32>,
    pub frame_us: u64,
}

impl Graphics {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn extract_page_rgba(&self, page_id: usize, out_w: u32, out_h: u32) -> Option<Vec<u8>> {
        let page = self.pages.get(&page_id)?;
        let tex = self.textures.get(page.texture)?.as_ref()?;
        let img = tex.image().ok()?;
        let w = out_w.max(1) as usize;
        let h = out_h.max(1) as usize;
        let mut out = vec![0u8; w * h * 4];
        let sx = page.source[0].max(0.0) as usize;
        let sy = page.source[1].max(0.0) as usize;
        let sw = page.source[2].max(0.0) as usize;
        let sh = page.source[3].max(0.0) as usize;
        let tx = page.target[0].max(0.0) as usize;
        let ty = page.target[1].max(0.0) as usize;
        let copy_w = sw
            .min(img.width.saturating_sub(sx))
            .min(w.saturating_sub(tx));
        let copy_h = sh
            .min(img.height.saturating_sub(sy))
            .min(h.saturating_sub(ty));
        for row in 0..copy_h {
            let src_off = ((sy + row) * img.width + sx) * 4;
            let dst_off = ((ty + row) * w + tx) * 4;
            out[dst_off..dst_off + copy_w * 4]
                .copy_from_slice(&img.rgba[src_off..src_off + copy_w * 4]);
        }
        Some(out)
    }

    pub fn parse(archive: &Archive<'_>, info: &GameInfo) -> Result<Self> {
        let mut graphics = Self::default();
        let tpag = archive.list(b"TPAG")?;
        graphics.pages.reserve(tpag.len());
        for pointer in tpag {
            let mut reader = archive.at(b"TPAG", pointer)?;
            let source = [
                reader.half()?,
                reader.half()?,
                reader.half()?,
                reader.half()?,
            ]
            .map(f64::from);
            let target = [
                reader.half()?,
                reader.half()?,
                reader.half()?,
                reader.half()?,
            ]
            .map(f64::from);
            reader.skip(4)?;
            let texture = reader.half()? as usize;
            graphics.pages.insert(
                pointer,
                PageItem {
                    source,
                    target,
                    texture,
                },
            );
        }
        let pointers = archive.list(b"TXTR")?;
        let size = pointers
            .get(1)
            .zip(pointers.first())
            .and_then(|(b, a)| b.checked_sub(*a))
            .filter(|value| matches!(value, 8 | 12 | 16 | 28));
        let guessed_size = if info.version >= [2022, 9, 0, 0] {
            28
        } else if info.version >= [2022, 3, 0, 0] {
            16
        } else if info.version >= [2, 0, 6, 0] {
            12
        } else {
            8
        };
        let mut blobs = Vec::with_capacity(pointers.len());
        for pointer in pointers {
            let mut reader = archive.at(b"TXTR", pointer)?;
            let header_size = size.unwrap_or(guessed_size);
            reader.skip(header_size - 4)?;
            let mut blob = reader.pointer()?;
            if size.is_none() && !is_embedded_texture(archive, blob) {
                for header_size in [8, 12, 16, 28] {
                    let mut probe = archive.at(b"TXTR", pointer)?;
                    if probe.skip(header_size - 4).is_ok() {
                        if let Ok(candidate) = probe.pointer() {
                            if is_embedded_texture(archive, candidate) {
                                blob = candidate;
                                break;
                            }
                        }
                    }
                }
            }
            blobs.push(blob);
        }
        let mut boundaries: Vec<_> = blobs
            .iter()
            .copied()
            .filter(|address| *address != 0)
            .collect();
        boundaries.sort_unstable();
        boundaries.dedup();
        graphics.textures.reserve(blobs.len());
        for address in blobs {
            let texture = if address == 0 {
                None
            } else {
                let mut reader = archive.at(b"TXTR", address)?;
                let index = boundaries.partition_point(|boundary| *boundary <= address);
                let len = boundaries
                    .get(index)
                    .map(|value| value - address)
                    .unwrap_or(reader.remaining());
                let encoded = reader.take(len)?;
                Some(Texture {
                    encoded: encoded.to_vec(),
                    decoded: OnceLock::new(),
                })
            };
            graphics.textures.push(texture);
        }

        let sprt = archive.list(b"SPRT")?;
        let sprt_end = archive.range(b"SPRT").map(|r| r.end).unwrap_or(0);
        graphics.sprites.reserve(sprt.len());
        for (idx, &pointer) in sprt.iter().enumerate() {
            let entry_end = sprt
                .get(idx + 1)
                .copied()
                .filter(|&next| next >= pointer)
                .unwrap_or(sprt_end);
            let mut reader = archive.at(b"SPRT", pointer)?;
            let name = archive.string(reader.pointer()?)?;
            let size = [reader.uint()?, reader.uint()?];
            let (left, right, bottom, top) =
                (reader.int()?, reader.int()?, reader.int()?, reader.int()?);
            reader.skip(12)?; // transparent, smooth, preload
            let bbox_mode = reader.uint()?;
            let sep_masks = reader.uint()?;
            let origin = [f64::from(reader.int()?), f64::from(reader.int()?)];
            let mut count = reader.int()?;
            let mut speed = None;
            let mut special = false;
            let mut nineslice_ptr = 0usize;
            if count == -1 {
                let version = reader.uint()?;
                special = reader.uint()? != 0;
                if info.version[0] >= 2 {
                    speed = Some((reader.single()?, reader.uint()? != 0));
                    if version >= 2 {
                        reader.skip(4)?;
                    }
                    if version >= 3 {
                        nineslice_ptr = reader.pointer()?;
                    }
                }
                count = if special { 0 } else { reader.int()? };
            }
            if count < 0 || count as usize > reader.remaining() / 4 {
                return Err(Error::new(format!(
                    "invalid texture frame count for {name}"
                )));
            }
            let frames = (0..count)
                .map(|_| reader.pointer())
                .collect::<Result<_>>()?;
            let mut masks = Vec::new();
            let avail = entry_end.saturating_sub(reader.position());
            if sep_masks == 1 && !special && avail >= 4 {
                let mask_count = reader.uint()? as usize;
                let mask_len = (size[0] as usize)
                    .div_ceil(8)
                    .saturating_mul(size[1] as usize);
                if mask_count > 0 && mask_len > 0 {
                    if let Some(total) = mask_count.checked_mul(mask_len) {
                        if total <= entry_end.saturating_sub(reader.position()) {
                            masks.reserve(mask_count);
                            for _ in 0..mask_count {
                                masks.push(reader.take(mask_len)?.to_vec());
                            }
                        }
                    }
                }
            }
            let nineslice = if nineslice_ptr != 0 {
                if let Ok(mut ns_reader) = archive.at(b"SPRT", nineslice_ptr) {
                    if ns_reader.remaining() >= 40 {
                        let left = f64::from(ns_reader.int()?);
                        let top = f64::from(ns_reader.int()?);
                        let right = f64::from(ns_reader.int()?);
                        let bottom = f64::from(ns_reader.int()?);
                        let enabled = ns_reader.uint()? != 0;
                        let tilemode = [
                            ns_reader.int()?,
                            ns_reader.int()?,
                            ns_reader.int()?,
                            ns_reader.int()?,
                            ns_reader.int()?,
                        ];
                        Some(NineSlice {
                            enabled,
                            left,
                            top,
                            right,
                            bottom,
                            tilemode,
                        })
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            graphics.sprites.push(Some(Sprite {
                name,
                size,
                origin,
                bounds: [left, top, right, bottom],
                bbox_mode,
                sep_masks,
                masks,
                speed,
                frames,
                nineslice,
                special,
            }));
        }
        if let Some(range) = archive.range(b"TGIN").filter(|range| range.len() > 4) {
            let mut groups = archive.open(b"TGIN")?;
            let revision = groups.uint()?;
            if revision != 1 {
                return Err(Error::new(format!("unknown TGIN revision {revision}")));
            }
            let pointers = groups.pointers()?;
            for (index, &pointer) in pointers.iter().enumerate() {
                let end = pointers.get(index + 1).copied().unwrap_or(range.end);
                let mut group = archive.at(b"TGIN", pointer)?;
                let name = archive.string(group.pointer()?)?;
                let first = group.pointer()?;
                let pages = if (group.position()..end).contains(&first) {
                    first
                } else {
                    group.skip(8)?;
                    group.pointer()?
                };
                let mut resources = archive.at(b"TGIN", pages)?;
                let count = resources.count(4)?;
                let ids = (0..count).map(|_| resources.int()).collect::<Result<_>>()?;
                graphics.texture_groups.insert(name, ids);
            }
        }
        if graphics.texture_groups.is_empty() {
            graphics.texture_groups.insert(
                Arc::from("Default"),
                (0..graphics.textures.len() as i32).collect(),
            );
        }

        graphics.fonts = crate::fonts::load_fonts(archive, info)?;
        for pointer in archive.list(b"BGND")? {
            let mut reader = archive.at(b"BGND", pointer)?;
            reader.skip(16)?;
            let page = reader.pointer()?;
            let mut bg = Background {
                page,
                tile_size: [0; 2],
                separation: [0; 2],
                border: [0; 2],
                columns: 0,
                frames: 0,
                tiles: Vec::new(),
                frame_us: 0,
            };
            if info.version[0] >= 2 {
                reader.skip(4)?;
                bg.tile_size = [reader.uint()?, reader.uint()?];
                if info.version >= [2024, 14, 1, 0] {
                    bg.separation = [reader.uint()?, reader.uint()?];
                }
                bg.border = [reader.uint()?, reader.uint()?];
                bg.columns = reader.uint()?;
                bg.frames = reader.uint()?;
                let count = u64::from(reader.uint()?) * u64::from(bg.frames);
                reader.skip(4)?;
                bg.frame_us = reader.long()?.max(0) as u64;
                if count > reader.remaining() as u64 / 4 {
                    return Err(Error::new("truncated tileset table"));
                }
                bg.tiles = (0..count).map(|_| reader.uint()).collect::<Result<_>>()?;
            }
            graphics.backgrounds.push(bg);
        }
        Ok(graphics)
    }

    #[inline]
    pub fn page_item(&self, pointer: usize) -> Option<&PageItem> {
        self.pages.get(&pointer)
    }

    #[inline]
    pub fn texture_image_view(&self, index: usize) -> Result<ImageView<'_>> {
        let texture = self
            .textures
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(|| Error::new("missing embedded texture page"))?;
        let image = texture.image()?;
        Ok(ImageView {
            width: image.width,
            height: image.height,
            rgba: &image.rgba,
        })
    }

    /// Decode all embedded texture pages ahead of time (in parallel on native targets)
    /// so first-use PNG/QOI/BZip2 decoding never causes a frame-time hitch mid-gameplay.
    pub fn prewarm_textures(&self) {
        let count = self.textures.len();
        if count == 0 {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::atomic::{AtomicUsize, Ordering};
            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(count)
                .max(1);
            if workers <= 1 {
                for tex in self.textures.iter().flatten() {
                    let _ = tex.image();
                }
                return;
            }
            let next = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| {
                        loop {
                            let idx = next.fetch_add(1, Ordering::Relaxed);
                            if idx >= count {
                                break;
                            }
                            if let Some(tex) = &self.textures[idx] {
                                let _ = tex.image();
                            }
                        }
                    });
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            for tex in self.textures.iter().flatten() {
                let _ = tex.image();
            }
        }
    }

    pub fn frame_size(&self, pointer: usize) -> Option<[u32; 2]> {
        let item = self.pages.get(&pointer)?;
        Some([item.target[2] as u32, item.target[3] as u32])
    }

    pub fn draw_font_sprite_shaded(
        &self,
        canvas: &mut Canvas,
        draw: &SpriteDraw,
        proportional: bool,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let sprite = self
            .sprite(draw.id)
            .ok_or_else(|| Error::new("missing font sprite"))?;
        if let Some(item) = sprite
            .frames
            .get(draw.frame as usize)
            .and_then(|pointer| self.pages.get(pointer))
        {
            let origin = if proportional {
                [item.target[0], 0.0]
            } else {
                [0.0, 0.0]
            };
            self.draw_item_shaded(canvas, item, draw, origin, shader)?;
        }
        Ok(())
    }

    pub fn prefetch_texture(&self, index: i32) -> Result<bool> {
        self.textures
            .get(index as usize)
            .and_then(Option::as_ref)
            .map(|texture| texture.image().map(|_| true))
            .transpose()
            .map(|result| result.unwrap_or(false))
    }

    pub fn texture_ready(&self, index: i32) -> bool {
        self.textures
            .get(index as usize)
            .and_then(Option::as_ref)
            .is_some_and(|texture| texture.decoded.get().is_some_and(Result::is_ok))
    }

    pub fn flush_texture(&mut self, index: i32) {
        if let Some(texture) = self
            .textures
            .get_mut(index as usize)
            .and_then(Option::as_mut)
        {
            texture.decoded.take();
        }
    }

    #[inline]
    pub fn sprite(&self, index: i32) -> Option<&Sprite> {
        self.sprites.get(usize::try_from(index).ok()?)?.as_ref()
    }

    #[inline]
    pub fn dynamic_sprite_frames(&self, id: i32) -> Option<&[Canvas]> {
        self.dynamic_sprites.get(&id).map(Vec::as_slice)
    }

    #[inline]
    pub fn background(&self, index: i32) -> Option<&Background> {
        self.backgrounds.get(usize::try_from(index).ok()?)
    }

    pub fn background_size(&self, index: i32) -> Option<[u32; 2]> {
        self.frame_size(self.background(index)?.page)
    }

    pub fn draw_background_shaded(
        &self,
        canvas: &mut Canvas,
        rect: [f64; 4],
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        if let Some(page) = self
            .background(style.id)
            .and_then(|bg| self.pages.get(&bg.page))
        {
            if let Some(part) = page_region(page, rect) {
                self.draw_item_shaded(canvas, &part, style, [0.0; 2], shader)?;
            }
        }
        Ok(())
    }

    pub fn sprite_texture_ref(&self, id: i32, frame: f64) -> Option<TextureRef> {
        let sprite = self.sprite(id)?;
        if self.dynamic_sprites.contains_key(&id) {
            return Some(TextureRef::DynamicSprite(id));
        }
        if sprite.frames.is_empty() {
            return None;
        }
        let index = ((frame + 1e-9).floor() as i64).rem_euclid(sprite.frames.len() as i64) as usize;
        let pointer = sprite.frames[index];
        (pointer != 0 && self.pages.contains_key(&pointer)).then_some(TextureRef::PageItem(pointer))
    }

    pub fn background_texture_ref(&self, id: i32) -> Option<TextureRef> {
        let bg = self.background(id)?;
        (bg.page != 0 && self.pages.contains_key(&bg.page)).then_some(TextureRef::PageItem(bg.page))
    }

    pub fn font_texture_ref(&self, id: i32) -> Option<TextureRef> {
        match self.fonts.get(usize::try_from(id).ok()?)?.as_ref()? {
            crate::fonts::Font::Atlas { page, .. } => {
                (*page != 0 && self.pages.contains_key(page)).then_some(TextureRef::PageItem(*page))
            }
            crate::fonts::Font::Sprite { sprite, .. } => self.sprite_texture_ref(*sprite, 0.0),
        }
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub fn page_image(&self, page_index: usize) -> Option<ImageView<'_>> {
        let texture = self.textures.get(page_index)?.as_ref()?;
        let img = texture.image().ok()?;
        Some(ImageView {
            width: img.width,
            height: img.height,
            rgba: &img.rgba,
        })
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub fn page_item_image(&self, pointer: usize) -> Option<ImageView<'_>> {
        let page = self.pages.get(&pointer)?;
        self.page_image(page.texture)
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub fn dynamic_sprite_image(&self, id: i32) -> Option<ImageView<'_>> {
        let canvas = self.dynamic_sprites.get(&id)?.first()?;
        let (w, h) = canvas.dimensions();
        Some(ImageView {
            width: w as usize,
            height: h as usize,
            rgba: canvas.pixels(),
        })
    }

    pub fn texture_page_dimensions(&self, page_index: usize) -> Option<(usize, usize)> {
        let texture = self.textures.get(page_index)?.as_ref()?;
        let image = texture.image().ok()?;
        Some((image.width, image.height))
    }

    pub fn texture_dimensions(
        &self,
        tex: TextureRef,
        surface_dims: Option<(u32, u32)>,
    ) -> (f64, f64, f64, f64) {
        match tex {
            TextureRef::PageItem(pointer) => {
                if let Some(page) = self.pages.get(&pointer) {
                    let (tw, th) = self.texture_page_dimensions(page.texture).unwrap_or((1, 1));
                    return (page.source[2], page.source[3], tw as f64, th as f64);
                }
                (0.0, 0.0, 1.0, 1.0)
            }
            TextureRef::Page(index) => {
                let (tw, th) = self.texture_page_dimensions(index).unwrap_or((1, 1));
                (tw as f64, th as f64, tw as f64, th as f64)
            }
            TextureRef::DynamicSprite(id) => {
                if let Some(canvas) = self.dynamic_sprites.get(&id).and_then(|v| v.first()) {
                    let (w, h) = canvas.dimensions();
                    return (f64::from(w), f64::from(h), f64::from(w), f64::from(h));
                }
                (0.0, 0.0, 1.0, 1.0)
            }
            TextureRef::Surface(_) => {
                let (w, h) = surface_dims.unwrap_or((1, 1));
                (f64::from(w), f64::from(h), f64::from(w), f64::from(h))
            }
        }
    }

    pub fn texture_uvs(&self, tex: TextureRef, surface_dims: Option<(u32, u32)>) -> [f64; 8] {
        match tex {
            TextureRef::PageItem(pointer) => {
                if let Some(page) = self.pages.get(&pointer) {
                    let (tw, th) = self.texture_page_dimensions(page.texture).unwrap_or((1, 1));
                    let tw = (tw.max(1)) as f64;
                    let th = (th.max(1)) as f64;
                    let [sx, sy, sw, sh] = page.source;
                    let [tx, ty, target_w, target_h] = page.target;
                    return [
                        sx / tw,
                        sy / th,
                        (sx + sw) / tw,
                        (sy + sh) / th,
                        tx,
                        ty,
                        if target_w > 0.0 { sw / target_w } else { 1.0 },
                        if target_h > 0.0 { sh / target_h } else { 1.0 },
                    ];
                }
                [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]
            }
            TextureRef::Page(_) | TextureRef::DynamicSprite(_) | TextureRef::Surface(_) => {
                let _ = surface_dims;
                [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]
            }
        }
    }

    pub fn sprite_uvs(&self, id: i32, frame: f64) -> Option<[f64; 8]> {
        let sprite = self.sprite(id)?;
        let tex = self.sprite_texture_ref(id, frame)?;
        let mut uvs = self.texture_uvs(tex, None);
        if let TextureRef::PageItem(pointer) = tex {
            if let Some(page) = self.pages.get(&pointer) {
                let sw = f64::from(sprite.size[0].max(1));
                let sh = f64::from(sprite.size[1].max(1));
                uvs[4] = page.target[0];
                uvs[5] = page.target[1];
                uvs[6] = page.target[2] / sw;
                uvs[7] = page.target[3] / sh;
            }
        }
        Some(uvs)
    }

    pub fn resolve_texture_image<'a>(
        &'a self,
        tex: TextureRef,
        surface: Option<&'a Canvas>,
        use_subregion: bool,
    ) -> Result<Option<(ImageView<'a>, [f64; 4])>> {
        match tex {
            TextureRef::PageItem(pointer) => {
                let Some(page) = self.pages.get(&pointer) else {
                    return Ok(None);
                };
                let Some(texture) = self.textures.get(page.texture).and_then(Option::as_ref) else {
                    return Ok(None);
                };
                let image = texture.image()?;
                let region = if use_subregion {
                    page.source
                } else {
                    [0.0, 0.0, image.width as f64, image.height as f64]
                };
                Ok(Some((
                    ImageView {
                        width: image.width,
                        height: image.height,
                        rgba: &image.rgba,
                    },
                    region,
                )))
            }
            TextureRef::Page(index) => {
                let Some(texture) = self.textures.get(index).and_then(Option::as_ref) else {
                    return Ok(None);
                };
                let image = texture.image()?;
                Ok(Some((
                    ImageView {
                        width: image.width,
                        height: image.height,
                        rgba: &image.rgba,
                    },
                    [0.0, 0.0, image.width as f64, image.height as f64],
                )))
            }
            TextureRef::DynamicSprite(id) => {
                let Some(canvas) = self.dynamic_sprites.get(&id).and_then(|v| v.first()) else {
                    return Ok(None);
                };
                Ok(Some((
                    ImageView {
                        width: canvas.width as usize,
                        height: canvas.height as usize,
                        rgba: &canvas.pixels,
                    },
                    [0.0, 0.0, f64::from(canvas.width), f64::from(canvas.height)],
                )))
            }
            TextureRef::Surface(_) => {
                let Some(canvas) = surface else {
                    return Ok(None);
                };
                Ok(Some((
                    ImageView {
                        width: canvas.width as usize,
                        height: canvas.height as usize,
                        rgba: &canvas.pixels,
                    },
                    [0.0, 0.0, f64::from(canvas.width), f64::from(canvas.height)],
                )))
            }
        }
    }

    pub fn draw_sprite_pos_shaded(
        &self,
        canvas: &mut Canvas,
        id: i32,
        frame: f64,
        corners: [[f64; 2]; 4],
        alpha: f64,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let Some(tex) = self.sprite_texture_ref(id, frame) else {
            return Ok(());
        };
        let Some((image, region)) = self.resolve_texture_image(tex, None, true)? else {
            return Ok(());
        };
        let color = Color::WHITE.rgba(alpha);
        let verts = [
            PrimitiveVertex {
                position: [corners[0][0], corners[0][1], 0.0],
                uv: [0.0, 0.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [corners[1][0], corners[1][1], 0.0],
                uv: [1.0, 0.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [corners[2][0], corners[2][1], 0.0],
                uv: [1.0, 1.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [corners[3][0], corners[3][1], 0.0],
                uv: [0.0, 1.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
        ];
        canvas.draw_primitives_shaded(
            4,
            &[verts[0], verts[1], verts[2], verts[0], verts[2], verts[3]],
            Some((image, region)),
            shader,
        );
        Ok(())
    }

    pub fn duplicate_sprite(&mut self, id: i32) -> Result<i32> {
        let Some(sprite) = self.sprite(id) else {
            return Ok(-1);
        };
        let new_id = self.sprites.len() as i32;
        let cloned = Sprite {
            name: Arc::from(format!("{}_dup_{new_id}", sprite.name)),
            size: sprite.size,
            bounds: sprite.bounds,
            bbox_mode: sprite.bbox_mode,
            sep_masks: sprite.sep_masks,
            masks: sprite.masks.clone(),
            origin: sprite.origin,
            speed: sprite.speed,
            frames: sprite.frames.clone(),
            nineslice: sprite.nineslice.clone(),
            special: sprite.special,
        };
        if let Some(frames) = self.dynamic_sprites.get(&id) {
            let mut copies = Vec::with_capacity(frames.len());
            for canvas in frames {
                let (w, h) = canvas.dimensions();
                let mut copy = Canvas::new(w, h)?;
                copy.copy_from(canvas);
                copies.push(copy);
            }
            self.dynamic_sprites.insert(new_id, copies);
        }
        self.sprites.push(Some(cloned));
        Ok(new_id)
    }

    pub fn set_sprite_bbox(&mut self, id: i32, bounds: [i32; 4]) -> Result<()> {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.bounds = bounds;
        }
        Ok(())
    }

    pub fn set_sprite_bbox_mode(&mut self, id: i32, mode: u32) {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.bbox_mode = mode;
        }
    }

    #[doc(hidden)]
    pub fn set_sprite_collision_mask(&mut self, id: i32, sep_masks: u32, masks: Vec<Vec<u8>>) {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.sep_masks = sep_masks;
            sprite.masks = masks;
        }
    }

    pub fn set_sprite_speed(&mut self, id: i32, speed: f64, per_frame: bool) -> Result<()> {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.speed = Some((speed, per_frame));
        }
        Ok(())
    }

    pub fn assign_sprite(&mut self, dst: i32, src: i32) -> Result<()> {
        let Some(src_spr) = self.sprite(src) else {
            return Ok(());
        };
        let (size, bounds, bbox_mode, sep_masks, masks, origin, speed, frames, nineslice, special) = (
            src_spr.size,
            src_spr.bounds,
            src_spr.bbox_mode,
            src_spr.sep_masks,
            src_spr.masks.clone(),
            src_spr.origin,
            src_spr.speed,
            src_spr.frames.clone(),
            src_spr.nineslice.clone(),
            src_spr.special,
        );
        let dyn_copy = if let Some(dyn_frames) = self.dynamic_sprites.get(&src) {
            let mut out = Vec::with_capacity(dyn_frames.len());
            for c in dyn_frames {
                let (w, h) = c.dimensions();
                let mut copy = Canvas::new(w, h)?;
                copy.copy_from(c);
                out.push(copy);
            }
            Some(out)
        } else {
            None
        };
        if let Some(dst_spr) = self.sprites.get_mut(dst as usize).and_then(Option::as_mut) {
            dst_spr.size = size;
            dst_spr.bounds = bounds;
            dst_spr.bbox_mode = bbox_mode;
            dst_spr.sep_masks = sep_masks;
            dst_spr.masks = masks;
            dst_spr.origin = origin;
            dst_spr.speed = speed;
            dst_spr.frames = frames;
            dst_spr.nineslice = nineslice;
            dst_spr.special = special;
            if let Some(out) = dyn_copy {
                self.dynamic_sprites.insert(dst, out);
            } else {
                self.dynamic_sprites.remove(&dst);
            }
        }
        Ok(())
    }

    pub fn merge_sprites(&mut self, dst: i32, src: i32) -> Result<()> {
        let Some(src_frames) = self.sprite(src).map(|s| s.frames.clone()) else {
            return Ok(());
        };
        if let Some(dst_spr) = self.sprites.get_mut(dst as usize).and_then(Option::as_mut) {
            dst_spr.frames.extend(src_frames);
        }
        Ok(())
    }

    pub fn add_sprite_from_png(
        &mut self,
        bytes: &[u8],
        imgnum: i32,
        remove_background: bool,
        smooth: bool,
        origin: [f64; 2],
    ) -> Result<i32> {
        let img = decode_texture(bytes)?;
        let total_w = img.width as i32;
        let total_h = img.height as i32;
        let count = imgnum.max(1).min(total_w.max(1));
        let frame_w = (total_w / count).max(1);
        let full = Canvas {
            width: img.width as u32,
            height: img.height as u32,
            pixels: img.rgba,
            depth_buffer: Vec::new(),
            projection: Projection::default(),
            matrix_mvp: None,
            viewport_rect: [0.0, 0.0, img.width as f64, img.height as f64],
            clip: [0, 0, total_w, total_h],
            raster: RasterState::default(),
        };
        let mut frames = Vec::with_capacity(count as usize);
        for i in 0..count {
            frames.push(full.crop(
                [i * frame_w, 0, frame_w, total_h],
                remove_background,
                smooth,
            )?);
        }
        self.new_sprite_frames(frames, origin)
    }

    pub fn new_sprite(&mut self, image: Canvas, origin: [f64; 2]) -> Result<i32> {
        self.new_sprite_frames(vec![image], origin)
    }

    pub fn new_sprite_frames(&mut self, frames: Vec<Canvas>, origin: [f64; 2]) -> Result<i32> {
        if frames.is_empty() {
            return Err(Error::new("dynamic sprite has no frames"));
        }
        let added_pixels: usize = frames.iter().map(|c| c.pixels.len()).sum();
        let current_pixels: usize = self
            .dynamic_sprites
            .values()
            .flat_map(|v| v.iter())
            .map(|image| image.pixels.len())
            .sum();
        if current_pixels + added_pixels > 128 * 1024 * 1024 {
            return Err(Error::new("dynamic sprite storage limit exceeded"));
        }
        let id = self.sprites.len() as i32;
        let (width, height) = frames[0].dimensions();
        let frame_count = frames.len();
        let sprite = Sprite {
            name: Arc::from(format!("__dynamic_sprite_{id}")),
            size: [width, height],
            bounds: [0, 0, width as i32 - 1, height as i32 - 1],
            bbox_mode: 0,
            sep_masks: 0,
            masks: Vec::new(),
            origin,
            speed: None,
            frames: vec![0; frame_count],
            nineslice: None,
            special: false,
        };
        self.dynamic_sprites.insert(id, frames);
        self.sprites.push(Some(sprite));
        Ok(id)
    }

    #[doc(hidden)]
    pub fn add_test_tileset(
        &mut self,
        image: Canvas,
        tile_size: [u32; 2],
        columns: u32,
        tiles: Vec<u32>,
    ) -> i32 {
        let (width, height) = image.dimensions();
        let tex_idx = self.textures.len();
        self.textures.push(Some(Texture {
            encoded: Vec::new(),
            decoded: {
                let cell = OnceLock::new();
                let _ = cell.set(Ok(Image {
                    width: width as usize,
                    height: height as usize,
                    rgba: image.pixels,
                }));
                cell
            },
        }));
        let page_key = self.pages.len() + 1;
        self.pages.insert(
            page_key,
            PageItem {
                source: [0.0, 0.0, f64::from(width), f64::from(height)],
                target: [0.0, 0.0, f64::from(width), f64::from(height)],
                texture: tex_idx,
            },
        );
        let id = self.backgrounds.len() as i32;
        self.backgrounds.push(Background {
            page: page_key,
            tile_size,
            separation: [0, 0],
            border: [0, 0],
            columns,
            frames: 1,
            tiles,
            frame_us: 0,
        });
        id
    }

    #[cfg(test)]
    pub fn draw_part(&self, canvas: &mut Canvas, rect: [f64; 4], style: &SpriteDraw) -> Result<()> {
        self.draw_part_shaded(canvas, rect, style, None)
    }

    pub fn draw_part_shaded(
        &self,
        canvas: &mut Canvas,
        rect: [f64; 4],
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let Some(sprite) = self.sprite(style.id) else {
            return Ok(());
        };
        if let Some(frames) = self.dynamic_sprites.get(&style.id) {
            if !frames.is_empty() {
                let idx = (style.frame.floor() as i64).rem_euclid(frames.len() as i64) as usize;
                canvas.draw_canvas_part_shaded(&frames[idx], rect, style, shader);
            }
        } else if let Some(page) = self.sprite_item(sprite, style.frame) {
            if let Some(part) = page_region(page, rect) {
                self.draw_item_shaded(canvas, &part, style, [0.0; 2], shader)?;
            }
        }
        Ok(())
    }

    fn sprite_item(&self, sprite: &Sprite, frame: f64) -> Option<&PageItem> {
        if sprite.frames.is_empty() {
            return None;
        }
        let index = ((frame + 1e-9).floor() as i64).rem_euclid(sprite.frames.len() as i64) as usize;
        self.pages.get(&sprite.frames[index])
    }

    pub fn draw_tiled_shaded(
        &self,
        canvas: &mut Canvas,
        mut style: SpriteDraw,
        background: bool,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let (size, origin) = if background {
            if let Some(size) = self.background_size(style.id) {
                (size.map(f64::from), [0.0; 2])
            } else {
                return Ok(());
            }
        } else if let Some(sprite) = self.sprite(style.id) {
            (sprite.size.map(f64::from), sprite.origin)
        } else {
            return Ok(());
        };
        let step = std::array::from_fn::<_, 2, _>(|i| (size[i] * style.scale[i]).abs());
        if step.iter().any(|&v| v <= 0.0 || !v.is_finite()) {
            return Ok(());
        }
        let visible = canvas.visible_rect();
        let shift: [f64; 2] = std::array::from_fn(|i| {
            origin[i] * style.scale[i] - (size[i] * style.scale[i]).min(0.0)
        });
        let start: [f64; 2] = std::array::from_fn(|i| {
            visible[i] + (style.position[i] - shift[i] - visible[i]).rem_euclid(step[i]) - step[i]
        });
        let count: [usize; 2] = std::array::from_fn(|i| (visible[i + 2] / step[i]).ceil() as usize);
        if count.iter().any(|&n| n > 8190) || count[0].saturating_mul(count[1]) > 1_000_000 {
            return Ok(());
        }
        for y in 0..count[1] + 2 {
            for x in 0..count[0] + 2 {
                style.position = [
                    start[0] + x as f64 * step[0] + shift[0],
                    start[1] + y as f64 * step[1] + shift[1],
                ];
                if background {
                    self.draw_background_shaded(
                        canvas,
                        [0.0, 0.0, size[0], size[1]],
                        &style,
                        shader,
                    )?;
                } else {
                    self.draw_shaded(canvas, &style, shader)?;
                }
            }
        }
        Ok(())
    }

    pub fn delete_sprite(&mut self, id: i32) -> bool {
        if self.dynamic_sprites.remove(&id).is_none() {
            return false;
        }
        if let Some(slot) = self.sprites.get_mut(id as usize) {
            *slot = None;
        }
        true
    }

    pub fn set_sprite_nineslice(&mut self, id: i32, ns: Option<NineSlice>) {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.nineslice = ns;
        }
    }

    pub fn sprite_origin(&mut self, id: i32, origin: [f64; 2]) -> Result<()> {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.origin = origin;
        }
        Ok(())
    }

    pub fn draw(&self, canvas: &mut Canvas, style: &SpriteDraw) -> Result<()> {
        self.draw_shaded(canvas, style, None)
    }

    pub fn draw_shaded(
        &self,
        canvas: &mut Canvas,
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        if style.id < 0 {
            return Ok(());
        }
        let Some(sprite) = self.sprite(style.id) else {
            return Ok(());
        };
        if let Some(ns) = sprite.nineslice.as_ref().filter(|ns| ns.enabled) {
            if style.scale[0] != 1.0 || style.scale[1] != 1.0 || ns.tilemode.iter().any(|&m| m == 4)
            {
                return self.draw_nineslice_shaded(
                    canvas,
                    sprite,
                    style,
                    ns,
                    sprite.origin,
                    shader,
                );
            }
        }
        if let Some(frames) = self.dynamic_sprites.get(&style.id) {
            if !frames.is_empty() {
                let idx = (style.frame.floor() as i64).rem_euclid(frames.len() as i64) as usize;
                canvas.draw_canvas_at_shaded(&frames[idx], style, sprite.origin, shader);
            }
            return Ok(());
        }
        if sprite.special {
            return Err(Error::new(format!(
                "unsupported sprite format for {}",
                sprite.name
            )));
        }
        if sprite.frames.is_empty() {
            return Ok(());
        }
        let frame =
            ((style.frame + 1e-9).floor() as i64).rem_euclid(sprite.frames.len() as i64) as usize;
        let pointer = sprite.frames[frame];
        if pointer == 0 {
            return Ok(());
        }
        let page = self
            .pages
            .get(&pointer)
            .ok_or_else(|| Error::new("missing texture page item"))?;
        self.draw_item_shaded(canvas, page, style, sprite.origin, shader)
    }

    pub fn draw_stretched_shaded(
        &self,
        canvas: &mut Canvas,
        style: &SpriteDraw,
        dest_size: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        if style.id < 0 {
            return Ok(());
        }
        let Some(sprite) = self.sprite(style.id) else {
            return Ok(());
        };
        let [w, h] = sprite.size.map(f64::from);
        if w <= 0.0 || h <= 0.0 {
            return Ok(());
        }
        let mut sized = style.clone();
        sized.scale = [dest_size[0] / w, dest_size[1] / h];
        if let Some(ns) = sprite.nineslice.as_ref().filter(|ns| ns.enabled) {
            self.draw_nineslice_shaded(canvas, sprite, &sized, ns, [0.0, 0.0], shader)
        } else {
            self.draw_part_shaded(canvas, [0.0, 0.0, w, h], &sized, shader)
        }
    }

    fn draw_nineslice_shaded(
        &self,
        canvas: &mut Canvas,
        sprite: &Sprite,
        style: &SpriteDraw,
        ns: &NineSlice,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let [w, h] = sprite.size.map(f64::from);
        let [sx, sy] = style.scale;
        let dw = w * sx.abs();
        let dh = h * sy.abs();
        if w <= 0.0 || h <= 0.0 || dw <= 0.0 || dh <= 0.0 || !dw.is_finite() || !dh.is_finite() {
            return Ok(());
        }
        let l = ns.left.clamp(0.0, w);
        let r = ns.right.clamp(0.0, w - l);
        let t = ns.top.clamp(0.0, h);
        let b = ns.bottom.clamp(0.0, h - t);
        let mw = (w - l - r).max(0.0);
        let mh = (h - t - b).max(0.0);

        let (dl, dr, dmw) = if l + r <= dw {
            (l, r, dw - l - r)
        } else if l + r > 0.0 {
            let dl = dw * (l / (l + r));
            (dl, dw - dl, 0.0)
        } else {
            (0.0, 0.0, dw)
        };
        let (dt, db, dmh) = if t + b <= dh {
            (t, b, dh - t - b)
        } else if t + b > 0.0 {
            let dt = dh * (t / (t + b));
            (dt, dh - dt, 0.0)
        } else {
            (0.0, 0.0, dh)
        };

        let x0 = -origin[0] * sx.abs();
        let y0 = -origin[1] * sy.abs();
        let xs = [
            (0.0, l, x0, dl),
            (l, mw, x0 + dl, dmw),
            (w - r, r, x0 + dl + dmw, dr),
        ];
        let ys = [
            (0.0, t, y0, dt),
            (t, mh, y0 + dt, dmh),
            (h - b, b, y0 + dt + dmh, db),
        ];
        let [cl, ct, cr, cb] = canvas.clip;
        if cl >= cr || ct >= cb {
            return Ok(());
        }
        let (sn, cs) = if style.angle != 0.0 {
            style.angle.to_radians().sin_cos()
        } else {
            (0.0, 1.0)
        };
        let mut vis_lx = [f64::INFINITY, f64::NEG_INFINITY];
        let mut vis_ly = [f64::INFINITY, f64::NEG_INFINITY];
        for [dx, dy] in [
            [f64::from(cl), f64::from(ct)],
            [f64::from(cr), f64::from(ct)],
            [f64::from(cl), f64::from(cb)],
            [f64::from(cr), f64::from(cb)],
        ] {
            let [wx, wy] = canvas.projection.to_world([dx, dy]);
            let rx = wx - style.position[0];
            let ry = wy - style.position[1];
            let fx = rx * cs - ry * sn;
            let fy = rx * sn + ry * cs;
            let lx = if sx < 0.0 { -fx } else { fx };
            let ly = if sy < 0.0 { -fy } else { fy };
            vis_lx[0] = vis_lx[0].min(lx);
            vis_lx[1] = vis_lx[1].max(lx);
            vis_ly[0] = vis_ly[0].min(ly);
            vis_ly[1] = vis_ly[1].max(ly);
        }
        let vis_x = if vis_lx[0].is_finite() && vis_lx[1].is_finite() {
            [vis_lx[0] - 1.0, vis_lx[1] + 1.0]
        } else {
            [f64::NEG_INFINITY, f64::INFINITY]
        };
        let vis_y = if vis_ly[0].is_finite() && vis_ly[1].is_finite() {
            [vis_ly[0] - 1.0, vis_ly[1] + 1.0]
        } else {
            [f64::NEG_INFINITY, f64::INFINITY]
        };

        #[derive(Clone, Copy)]
        struct Span {
            src: f64,
            src_len: f64,
            dst: f64,
            dst_len: f64,
            flip: bool,
        }
        fn collect_spans(
            src: f64,
            src_len: f64,
            dst: f64,
            dst_len: f64,
            mode: i32,
            vis: [f64; 2],
            out: &mut Vec<Span>,
        ) {
            out.clear();
            if src_len <= 0.0 || dst_len <= 1e-6 || mode == 4 {
                return;
            }
            if dst + dst_len <= vis[0] || dst >= vis[1] {
                return;
            }
            if mode == 0 {
                out.push(Span {
                    src,
                    src_len,
                    dst,
                    dst_len,
                    flip: false,
                });
                return;
            }
            let total_tiles = if mode == 3 {
                ((dst_len + 1e-6) / src_len).floor().max(0.0) as u64
            } else {
                ((dst_len - 1e-6) / src_len).ceil().max(0.0) as u64
            };
            if total_tiles == 0 {
                return;
            }
            let k_start = if vis[0].is_finite() {
                (((vis[0] - dst) / src_len).floor().max(0.0) as u64).min(total_tiles)
            } else {
                0
            };
            let k_end = if vis[1].is_finite() {
                (((vis[1] - dst) / src_len).ceil().max(0.0) as u64).min(total_tiles)
            } else {
                total_tiles
            };
            for idx in k_start..k_end {
                let offset = idx as f64 * src_len;
                let rem = dst_len - offset;
                if rem <= 1e-6 {
                    break;
                }
                let piece = rem.min(src_len);
                let flip = mode == 2 && (idx & 1) == 1;
                let piece_src = if flip { src + (src_len - piece) } else { src };
                out.push(Span {
                    src: piece_src,
                    src_len: piece,
                    dst: dst + offset,
                    dst_len: piece,
                    flip,
                });
            }
        }

        let mut x_spans = Vec::with_capacity(8);
        let mut y_spans = Vec::with_capacity(8);
        for (row, &(sy_src, sh_src, dy_dst, dh_dst)) in ys.iter().enumerate() {
            if sh_src <= 0.0 || dh_dst <= 0.0 {
                continue;
            }
            for (col, &(sx_src, sw_src, dx_dst, dw_dst)) in xs.iter().enumerate() {
                if sw_src <= 0.0 || dw_dst <= 0.0 {
                    continue;
                }
                let (mode_x, mode_y) = match (col, row) {
                    (0, 1) => (0, ns.tilemode[0]),              // left
                    (1, 0) => (ns.tilemode[1], 0),              // top
                    (2, 1) => (0, ns.tilemode[2]),              // right
                    (1, 2) => (ns.tilemode[3], 0),              // bottom
                    (1, 1) => (ns.tilemode[4], ns.tilemode[4]), // center
                    _ => (0, 0),                                // corners
                };
                if mode_x == 4 || mode_y == 4 {
                    continue;
                }
                collect_spans(sx_src, sw_src, dx_dst, dw_dst, mode_x, vis_x, &mut x_spans);
                collect_spans(sy_src, sh_src, dy_dst, dh_dst, mode_y, vis_y, &mut y_spans);
                for &ysp in &y_spans {
                    let ly = if ysp.flip {
                        ysp.dst + ysp.dst_len
                    } else {
                        ysp.dst
                    };
                    let fy = if sy < 0.0 { -ly } else { ly };
                    let sub_sy = (ysp.dst_len / ysp.src_len)
                        * if (sy < 0.0) ^ ysp.flip { -1.0 } else { 1.0 };
                    for &xsp in &x_spans {
                        let lx = if xsp.flip {
                            xsp.dst + xsp.dst_len
                        } else {
                            xsp.dst
                        };
                        let fx = if sx < 0.0 { -lx } else { lx };
                        let sub_sx = (xsp.dst_len / xsp.src_len)
                            * if (sx < 0.0) ^ xsp.flip { -1.0 } else { 1.0 };
                        let mut sub = style.clone();
                        sub.position = [
                            style.position[0] + fx * cs + fy * sn,
                            style.position[1] - fx * sn + fy * cs,
                        ];
                        sub.scale = [sub_sx, sub_sy];
                        self.draw_part_shaded(
                            canvas,
                            [xsp.src, ysp.src, xsp.src_len, ysp.src_len],
                            &sub,
                            shader,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn extract_sprite_icon(&self) -> Option<Canvas> {
        let mut best: Option<(i32, usize)> = None;
        for (idx, slot) in self.sprites.iter().enumerate() {
            let Some(spr) = slot.as_ref() else {
                continue;
            };
            if spr.special || spr.frames.is_empty() || spr.frames[0] == 0 {
                continue;
            }
            let [w, h] = spr.size;
            if w < 8 || h < 8 || w > 512 || h > 512 {
                continue;
            }
            let lower = spr.name.to_ascii_lowercase();
            let aspect = (w.max(h) as f64) / (w.min(h).max(1) as f64);
            let mut score = 0i32;
            if lower.contains("heart") && (lower.contains("logo") || lower == "spr_heart") {
                score += 120;
            } else if lower.contains("icon") {
                score += 100;
            } else if lower.contains("heart") {
                score += 90;
            } else if lower.contains("logo") {
                score += 75;
            } else {
                score += 10;
            }
            if aspect <= 1.25 {
                score += 30;
            } else if aspect <= 2.0 {
                score += 10;
            } else {
                score -= 20;
            }
            if (16..=128).contains(&w) && (16..=128).contains(&h) {
                score += 15;
            }
            if best.is_none_or(|(best_score, _)| score > best_score) {
                best = Some((score, idx));
            }
        }
        let (_, spr_idx) = best?;
        let spr = self.sprite(spr_idx as i32)?;
        let [w, h] = spr.size;
        let side = w.max(h);
        let scale = if side < 64 {
            (64 / side.max(1)).max(1)
        } else {
            1
        };
        let out_side = (side * scale).clamp(16, 256);
        let mut canvas = Canvas::new(out_side, out_side).ok()?;
        let mut draw = crate::render_state::default_sprite_draw([
            f64::from(out_side - w * scale) * 0.5 + spr.origin[0] * f64::from(scale),
            f64::from(out_side - h * scale) * 0.5 + spr.origin[1] * f64::from(scale),
        ]);
        draw.id = spr_idx as i32;
        draw.scale = [f64::from(scale), f64::from(scale)];
        self.draw_shaded(&mut canvas, &draw, None).ok()?;
        // Verify it actually drew at least one non-transparent pixel.
        if canvas.pixels().chunks_exact(4).any(|px| px[3] > 0) {
            Some(canvas)
        } else {
            None
        }
    }

    fn draw_item_shaded(
        &self,
        canvas: &mut Canvas,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let image = self.texture_image_view(page.texture)?;
        canvas.blit_with_shader(image, page, style, origin, shader);
        Ok(())
    }
}

#[inline]
pub fn page_region(page: &PageItem, region: [f64; 4]) -> Option<PageItem> {
    let [x, y, width, height] = region;
    let [target_x, target_y, target_w, target_h] = page.target;
    if width <= 0.0 || height <= 0.0 || target_w <= 0.0 || target_h <= 0.0 {
        return None;
    }
    let left = target_x.max(x);
    let top = target_y.max(y);
    let width = (x + width).min(target_x + target_w) - left;
    let height = (y + height).min(target_y + target_h) - top;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x_scale = page.source[2] / target_w;
    let y_scale = page.source[3] / target_h;
    Some(PageItem {
        source: [
            page.source[0] + (left - target_x) * x_scale,
            page.source[1] + (top - target_y) * y_scale,
            width * x_scale,
            height * y_scale,
        ],
        target: [left - x, top - y, width, height],
        texture: page.texture,
    })
}

fn is_embedded_texture(archive: &Archive<'_>, pointer: usize) -> bool {
    archive
        .at(b"TXTR", pointer)
        .and_then(|mut reader| reader.take(8))
        .is_ok_and(|bytes| {
            bytes == PNG_SIGNATURE || bytes.starts_with(b"fioq") || bytes.starts_with(b"2zoq")
        })
}
