#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::archive::{Archive, Cursor};
use crate::graphics::{Canvas, Color, Graphics, SpriteDraw};
use crate::program::GameInfo;
use crate::render_state::default_sprite_draw;
use crate::shaders::PreparedShader;
use crate::{Error, Result, Value};
use std::sync::Arc;

pub(crate) const ELEMENT_ID_BASE: i32 = 2_000_000;

#[derive(Clone)]
pub(crate) struct Layer {
    pub id: i32,
    pub name: Arc<str>,
    pub depth: i32,
    pub position: [f64; 2],
    pub speed: [f64; 2],
    pub visible: bool,
    pub shader: i32,
    pub fx: Option<Value>,
    pub fx_enabled: bool,
    pub begin_script: Option<Value>,
    pub end_script: Option<Value>,
    pub extra_tiles: Vec<Tile>,
    pub extra_sprites: Vec<LayerSprite>,
    pub data: LayerData,
}

#[derive(Clone)]
pub(crate) enum LayerData {
    Empty,
    Instances(Vec<i32>),
    Background(Backdrop),
    Assets {
        tiles: Vec<Tile>,
        sprites: Vec<LayerSprite>,
    },
    TileMap(TileMap),
}

#[derive(Clone)]
pub(crate) struct Backdrop {
    pub element_id: i32,
    pub asset: i32,
    pub legacy: bool,
    pub visible: bool,
    pub tiled: [bool; 2],
    pub stretch: bool,
    pub scale: [f64; 2],
    pub tint: u32,
    pub frame: f64,
    pub speed: f64,
    pub per_step: bool,
}

#[derive(Clone)]
pub(crate) struct TileMap {
    pub element_id: i32,
    pub tileset: i32,
    pub width: usize,
    pub height: usize,
    pub position: [f64; 2],
    pub cells: Vec<u32>,
    pub frame: Option<i32>,
}

impl TileMap {
    pub fn index(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        (x < self.width && y < self.height).then(|| y * self.width + x)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Tile {
    pub element_id: i32,
    pub asset: i32,
    pub position: [f64; 2],
    pub region: [f64; 4],
    pub scale: [f64; 2],
    pub depth: i32,
    pub tint: u32,
    pub legacy: bool,
    pub visible: bool,
}

#[derive(Clone)]
pub(crate) struct LayerSprite {
    pub element_id: i32,
    pub name: Arc<str>,
    pub sprite: i32,
    pub position: [f64; 2],
    pub scale: [f64; 2],
    pub tint: u32,
    pub speed: f64,
    pub per_step: bool,
    pub frame: f64,
    pub angle: f64,
}

impl Layer {
    pub fn empty(id: i32, name: Arc<str>, depth: i32) -> Self {
        Self {
            id,
            name,
            depth,
            position: [0.0; 2],
            speed: [0.0; 2],
            visible: true,
            shader: -1,
            fx: None,
            fx_enabled: true,
            begin_script: None,
            end_script: None,
            extra_tiles: Vec::new(),
            extra_sprites: Vec::new(),
            data: LayerData::Empty,
        }
    }

    #[inline]
    pub fn has_drawable_assets(&self) -> bool {
        !matches!(self.data, LayerData::Empty | LayerData::Instances(_))
            || !self.extra_sprites.is_empty()
            || !self.extra_tiles.is_empty()
    }

    pub fn find_sprite(&self, elem: i32) -> Option<&LayerSprite> {
        if let LayerData::Assets { sprites, .. } = &self.data {
            if let Some(s) = sprites.iter().find(|s| s.element_id == elem) {
                return Some(s);
            }
        }
        self.extra_sprites.iter().find(|s| s.element_id == elem)
    }

    pub fn find_sprite_mut(&mut self, elem: i32) -> Option<&mut LayerSprite> {
        if let LayerData::Assets { sprites, .. } = &mut self.data {
            if let Some(s) = sprites.iter_mut().find(|s| s.element_id == elem) {
                return Some(s);
            }
        }
        self.extra_sprites.iter_mut().find(|s| s.element_id == elem)
    }

    pub fn find_tile(&self, elem: i32) -> Option<&Tile> {
        if let LayerData::Assets { tiles, .. } = &self.data {
            if let Some(t) = tiles.iter().find(|t| t.element_id == elem) {
                return Some(t);
            }
        }
        self.extra_tiles.iter().find(|t| t.element_id == elem)
    }

    pub fn find_tile_mut(&mut self, elem: i32) -> Option<&mut Tile> {
        if let LayerData::Assets { tiles, .. } = &mut self.data {
            if let Some(t) = tiles.iter_mut().find(|t| t.element_id == elem) {
                return Some(t);
            }
        }
        self.extra_tiles.iter_mut().find(|t| t.element_id == elem)
    }

    pub fn push_sprite(&mut self, sprite: LayerSprite) {
        match &mut self.data {
            LayerData::Assets { sprites, .. } => sprites.push(sprite),
            LayerData::Empty => {
                self.data = LayerData::Assets {
                    tiles: Vec::new(),
                    sprites: vec![sprite],
                };
            }
            _ => self.extra_sprites.push(sprite),
        }
    }

    pub fn push_tile(&mut self, tile: Tile) {
        match &mut self.data {
            LayerData::Assets { tiles, .. } => tiles.push(tile),
            LayerData::Empty => {
                self.data = LayerData::Assets {
                    tiles: vec![tile],
                    sprites: Vec::new(),
                };
            }
            _ => self.extra_tiles.push(tile),
        }
    }

    pub fn remove_sprite(&mut self, elem: i32) -> Option<LayerSprite> {
        if let LayerData::Assets { sprites, .. } = &mut self.data {
            if let Some(pos) = sprites.iter().position(|s| s.element_id == elem) {
                return Some(sprites.remove(pos));
            }
        }
        if let Some(pos) = self.extra_sprites.iter().position(|s| s.element_id == elem) {
            return Some(self.extra_sprites.remove(pos));
        }
        None
    }

    pub fn remove_tile(&mut self, elem: i32) -> Option<Tile> {
        if let LayerData::Assets { tiles, .. } = &mut self.data {
            if let Some(pos) = tiles.iter().position(|t| t.element_id == elem) {
                return Some(tiles.remove(pos));
            }
        }
        if let Some(pos) = self.extra_tiles.iter().position(|t| t.element_id == elem) {
            return Some(self.extra_tiles.remove(pos));
        }
        None
    }

    pub fn read(
        archive: &Archive<'_>,
        info: &GameInfo,
        pointer: usize,
        legacy_bg: usize,
        legacy_tiles: usize,
    ) -> Result<Vec<Self>> {
        let mut layers = Vec::new();
        let mut next_elem = ELEMENT_ID_BASE;
        let mut alloc_elem = || {
            let id = next_elem;
            next_elem = next_elem.saturating_add(1);
            id
        };
        for pointer in room_list(archive, pointer)? {
            let mut reader = archive.at(b"ROOM", pointer)?;
            let name = archive.string(reader.pointer()?)?;
            let id = reader.int()?;
            let kind = reader.uint()?;
            let depth = reader.int()?;
            let position = [reader.single()?, reader.single()?];
            let speed = [reader.single()?, reader.single()?];
            let visible = reader.uint()? != 0;
            if info.version >= [2022, 1, 0, 0] {
                reader.skip(8)?;
                let properties = reader.count(12)?;
                reader.skip(properties * 12)?;
            }
            let data = match kind {
                1 => {
                    let visible = reader.int()? != 0;
                    reader.skip(4)?;
                    let asset = reader.int()?;
                    let tiled = [reader.int()? != 0, reader.int()? != 0];
                    let stretch = reader.int()? != 0;
                    let tint = reader.uint()?;
                    let frame = reader.single()?;
                    let speed = reader.single()?;
                    let per_step = reader.uint()? != 0;
                    LayerData::Background(Backdrop {
                        element_id: alloc_elem(),
                        asset,
                        legacy: false,
                        visible,
                        tiled,
                        stretch,
                        scale: [1.0, 1.0],
                        tint,
                        frame,
                        speed,
                        per_step,
                    })
                }
                2 => {
                    let count = reader.count(4)?;
                    LayerData::Instances((0..count).map(|_| reader.int()).collect::<Result<_>>()?)
                }
                3 => {
                    let tiles = read_tiles(archive, reader.pointer()?, false, &mut alloc_elem)?;
                    let sprites = room_list(archive, reader.pointer()?)?
                        .into_iter()
                        .map(|pointer| {
                            let mut reader = archive.at(b"ROOM", pointer)?;
                            let name = archive.string(reader.pointer()?)?;
                            Ok(LayerSprite {
                                element_id: alloc_elem(),
                                name,
                                sprite: reader.int()?,
                                position: [f64::from(reader.int()?), f64::from(reader.int()?)],
                                scale: [reader.single()?, reader.single()?],
                                tint: reader.uint()?,
                                speed: reader.single()?,
                                per_step: reader.uint()? != 0,
                                frame: reader.single()?,
                                angle: reader.single()?,
                            })
                        })
                        .collect::<Result<_>>()?;
                    LayerData::Assets { tiles, sprites }
                }
                4 => LayerData::TileMap(read_tilemap(
                    &mut reader,
                    info.version >= [2024, 2, 0, 0],
                    alloc_elem(),
                )?),
                _ => LayerData::Empty,
            };
            layers.push(Self {
                id,
                name,
                depth,
                position,
                speed,
                visible,
                shader: -1,
                fx: None,
                fx_enabled: true,
                begin_script: None,
                end_script: None,
                extra_tiles: Vec::new(),
                extra_sprites: Vec::new(),
                data,
            });
        }

        if info.version[0] < 2 {
            for (index, pointer) in room_list(archive, legacy_bg)?.into_iter().enumerate() {
                let mut reader = archive.at(b"ROOM", pointer)?;
                let visible = reader.int()? != 0;
                let foreground = reader.int()? != 0;
                let asset = reader.int()?;
                let position = [f64::from(reader.int()?), f64::from(reader.int()?)];
                let tiled = [reader.int()? != 0, reader.int()? != 0];
                let speed = [f64::from(reader.int()?), f64::from(reader.int()?)];
                let stretch = reader.int()? != 0;
                layers.push(Self {
                    id: -2 - index as i32,
                    name: Arc::from(format!("background{index}")),
                    depth: if foreground { i32::MIN } else { i32::MAX },
                    position,
                    speed,
                    visible,
                    shader: -1,
                    fx: None,
                    fx_enabled: true,
                    begin_script: None,
                    end_script: None,
                    extra_tiles: Vec::new(),
                    extra_sprites: Vec::new(),
                    data: LayerData::Background(Backdrop {
                        element_id: alloc_elem(),
                        asset,
                        legacy: true,
                        visible,
                        tiled,
                        stretch,
                        scale: [1.0, 1.0],
                        tint: u32::MAX,
                        frame: 0.0,
                        speed: 0.0,
                        per_step: true,
                    }),
                });
            }
        }
        if pointer == 0 {
            for (index, tile) in read_tiles(
                archive,
                legacy_tiles,
                info.version[0] < 2,
                &mut alloc_elem,
            )?
            .into_iter()
            .enumerate()
            {
                layers.push(Self {
                    data: LayerData::Assets {
                        tiles: vec![tile],
                        sprites: Vec::new(),
                    },
                    ..Self::empty(i32::MIN + index as i32, Arc::from(""), tile.depth)
                });
            }
        }
        Ok(layers)
    }

    pub fn advance(&mut self, graphics: &Graphics, fps: f64) {
        self.position[0] += self.speed[0];
        self.position[1] += self.speed[1];
        match &mut self.data {
            LayerData::Background(bg) if !bg.legacy && bg.asset >= 0 => {
                if let Some(sprite) = graphics.sprite(bg.asset).filter(|s| !s.frames.is_empty()) {
                    let rate = sprite_frame_rate(sprite.speed, bg.per_step, fps);
                    bg.frame = (bg.frame + bg.speed * rate).rem_euclid(sprite.frames.len() as f64);
                }
            }
            LayerData::Assets { sprites, .. } => {
                for item in sprites {
                    if let Some(sprite) = graphics
                        .sprite(item.sprite)
                        .filter(|s| !s.frames.is_empty())
                    {
                        let rate = sprite_frame_rate(sprite.speed, item.per_step, fps);
                        item.frame =
                            (item.frame + item.speed * rate).rem_euclid(sprite.frames.len() as f64);
                    }
                }
            }
            _ => {}
        }
        for item in &mut self.extra_sprites {
            if let Some(sprite) = graphics
                .sprite(item.sprite)
                .filter(|s| !s.frames.is_empty())
            {
                let rate = sprite_frame_rate(sprite.speed, item.per_step, fps);
                item.frame =
                    (item.frame + item.speed * rate).rem_euclid(sprite.frames.len() as f64);
            }
        }
    }

    pub fn draw(
        &self,
        graphics: &Graphics,
        canvas: &mut Canvas,
        step: u64,
        fps: f64,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        if !self.visible {
            return Ok(());
        }
        let at = self.position;
        let draw_tiles = |tiles: &[Tile], canvas: &mut Canvas| -> Result<()> {
            for tile in tiles {
                if !tile.visible {
                    continue;
                }
                let mut draw =
                    default_sprite_draw([at[0] + tile.position[0], at[1] + tile.position[1]]);
                draw.id = tile.asset;
                draw.scale = tile.scale;
                tint(&mut draw, tile.tint);
                if tile.legacy {
                    graphics.draw_background_shaded(canvas, tile.region, &draw, shader)?;
                } else {
                    graphics.draw_part_shaded(canvas, tile.region, &draw, shader)?;
                }
            }
            Ok(())
        };
        let draw_sprites = |sprites: &[LayerSprite], canvas: &mut Canvas| -> Result<()> {
            for sprite in sprites {
                let mut draw = default_sprite_draw([
                    at[0] + sprite.position[0],
                    at[1] + sprite.position[1],
                ]);
                draw.id = sprite.sprite;
                draw.scale = sprite.scale;
                draw.angle = sprite.angle;
                draw.frame = sprite.frame;
                tint(&mut draw, sprite.tint);
                graphics.draw_shaded(canvas, &draw, shader)?;
            }
            Ok(())
        };
        match &self.data {
            LayerData::Background(backdrop) if backdrop.visible => {
                if backdrop.asset >= 0 {
                    backdrop.draw(graphics, canvas, at, step, fps, shader)?;
                } else if !backdrop.legacy {
                    backdrop.draw_color(canvas);
                }
            }
            LayerData::Assets { tiles, sprites } => {
                draw_tiles(tiles, canvas)?;
                draw_sprites(sprites, canvas)?;
            }
            LayerData::TileMap(map) => map.draw(graphics, canvas, at, step, fps, shader)?,
            _ => {}
        }
        if !self.extra_tiles.is_empty() {
            draw_tiles(&self.extra_tiles, canvas)?;
        }
        if !self.extra_sprites.is_empty() {
            draw_sprites(&self.extra_sprites, canvas)?;
        }
        Ok(())
    }
}

impl Backdrop {
    fn draw_color(&self, canvas: &mut Canvas) {
        let alpha = f64::from(self.tint >> 24) / 255.0;
        if alpha <= 0.0 {
            return;
        }
        canvas.fill_clip(Color(self.tint & 0x00ff_ffff), alpha);
    }

    fn draw(
        &self,
        graphics: &Graphics,
        canvas: &mut Canvas,
        at: [f64; 2],
        _step: u64,
        _fps: f64,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let size = if self.legacy {
            graphics.background_size(self.asset)
        } else {
            graphics.sprite(self.asset).map(|sprite| sprite.size)
        };
        let Some(size) = size.filter(|size| !size.contains(&0)) else {
            return Ok(());
        };
        let [w, h] = size.map(f64::from);
        let [left, top, cw, ch] = canvas.visible_rect();
        let mut draw = default_sprite_draw(at);
        draw.id = self.asset;
        draw.frame = self.frame;
        tint(&mut draw, self.tint);
        draw.scale = if self.stretch {
            [cw / w, ch / h]
        } else {
            self.scale
        };
        let step_w = (w * draw.scale[0]).abs();
        let step_h = (h * draw.scale[1]).abs();
        if step_w <= 0.0 || step_h <= 0.0 || !step_w.is_finite() || !step_h.is_finite() {
            return Ok(());
        }
        let repeat = |tiled: bool, offset: f64, size: f64, min: f64, span: f64| -> (f64, usize) {
            if tiled {
                let start = min + (offset - min).rem_euclid(size) - size;
                (
                    start,
                    ((min + span - start) / size).ceil().min(8192.0) as usize,
                )
            } else {
                (offset, 1)
            }
        };
        let (x0, nx) = repeat(self.tiled[0], at[0], step_w, left, cw);
        let (y0, ny) = repeat(self.tiled[1], at[1], step_h, top, ch);
        for y in 0..ny {
            for x in 0..nx {
                draw.position = [x0 + x as f64 * step_w, y0 + y as f64 * step_h];
                if self.legacy {
                    graphics.draw_background_shaded(canvas, [0.0, 0.0, w, h], &draw, shader)?;
                } else {
                    graphics.draw_part_shaded(canvas, [0.0, 0.0, w, h], &draw, shader)?;
                }
            }
        }
        Ok(())
    }
}

impl TileMap {
    pub(crate) fn draw(
        &self,
        graphics: &Graphics,
        canvas: &mut Canvas,
        layer_at: [f64; 2],
        step: u64,
        fps: f64,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let at = [layer_at[0] + self.position[0], layer_at[1] + self.position[1]];
        let Some(bg) = graphics
            .background(self.tileset)
            .filter(|bg| bg.columns != 0 && bg.frames != 0 && !bg.tile_size.contains(&0))
        else {
            return Ok(());
        };
        let Some(page) = graphics.page_item(bg.page) else {
            return Ok(());
        };
        let image = graphics.texture_image_view(page.texture)?;
        let [w, h] = bg.tile_size.map(f64::from);
        let [left, top, cw, ch] = canvas.visible_rect();
        let bounds = |offset: f64,
                      size: f64,
                      start: f64,
                      span: f64,
                      tiles: usize|
         -> std::ops::Range<usize> {
            let min = ((start - offset) / size).floor().max(0.0) as usize;
            let max = ((start + span - offset) / size).ceil().max(0.0) as usize;
            min.min(tiles)..max.min(tiles)
        };
        let xs = bounds(at[0], w, left, cw, self.width);
        let ys = bounds(at[1], h, top, ch, self.height);
        let frame = if let Some(forced) = self.frame {
            (forced.max(0) as usize) % bg.frames as usize
        } else if bg.frame_us == 0 {
            0
        } else {
            (step as f64 * 1_000_000.0 / fps / bg.frame_us as f64) as usize % bg.frames as usize
        };
        let xborder = f64::from(bg.border[0]);
        let yborder = f64::from(bg.border[1]);
        let x_pitch = w + xborder * 2.0 + f64::from(bg.separation[0]);
        let y_pitch = h + yborder * 2.0 + f64::from(bg.separation[1]);
        let origin = [w * 0.5, h * 0.5];
        for y in ys {
            let row_off = y * self.width;
            let pos_y = at[1] + (y as f64 + 0.5) * h;
            for x in xs.clone() {
                let bits = self.cells[row_off + x];
                let tile = bits & 0x7ffff;
                if tile == 0 || bits == u32::MAX {
                    continue;
                }
                let Some(&tile) = bg.tiles.get(tile as usize * bg.frames as usize + frame) else {
                    continue;
                };
                let source_x = f64::from(tile % bg.columns) * x_pitch + xborder;
                let source_y = f64::from(tile / bg.columns) * y_pitch + yborder;
                let Some(part) = crate::graphics::page_region(page, [source_x, source_y, w, h])
                else {
                    continue;
                };
                let mut draw = default_sprite_draw([at[0] + (x as f64 + 0.5) * w, pos_y]);
                draw.id = self.tileset;
                if bits & (1 << 28) != 0 {
                    draw.scale[0] = -1.0;
                }
                if bits & (1 << 29) != 0 {
                    draw.scale[1] = -1.0;
                }
                if bits & (1 << 30) != 0 {
                    draw.angle = -90.0;
                }
                canvas.blit_with_shader(image, &part, &draw, origin, shader);
            }
        }
        Ok(())
    }
}

fn sprite_frame_rate(sprite_speed: Option<(f64, bool)>, elem_per_step: bool, fps: f64) -> f64 {
    match sprite_speed {
        Some((speed, true)) => speed,
        Some((speed, false)) => speed / fps.max(1.0),
        None => {
            if elem_per_step {
                1.0
            } else {
                1.0 / fps.max(1.0)
            }
        }
    }
}

fn tint(draw: &mut SpriteDraw, color: u32) {
    draw.blend = Color(color & 0x00ff_ffff);
    draw.alpha = f64::from(color >> 24) / 255.0;
}

fn room_list(archive: &Archive<'_>, pointer: usize) -> Result<Vec<usize>> {
    if pointer == 0 {
        Ok(Vec::new())
    } else {
        archive.at(b"ROOM", pointer)?.pointers()
    }
}

fn read_tiles(
    archive: &Archive<'_>,
    pointer: usize,
    legacy: bool,
    alloc_elem: &mut impl FnMut() -> i32,
) -> Result<Vec<Tile>> {
    room_list(archive, pointer)?
        .into_iter()
        .map(|pointer| {
            let mut reader = archive.at(b"ROOM", pointer)?;
            let position = [f64::from(reader.int()?), f64::from(reader.int()?)];
            let asset = reader.int()?;
            let region = [
                f64::from(reader.int()?),
                f64::from(reader.int()?),
                f64::from(reader.uint()?),
                f64::from(reader.uint()?),
            ];
            let depth = reader.int()?;
            reader.skip(4)?;
            let scale = [reader.single()?, reader.single()?];
            let tint = reader.uint()?;
            Ok(Tile {
                element_id: alloc_elem(),
                asset,
                position,
                region,
                scale,
                depth,
                tint,
                legacy,
                visible: true,
            })
        })
        .collect()
}

fn read_tilemap(
    reader: &mut Cursor<'_>,
    compressed: bool,
    element_id: i32,
) -> Result<TileMap> {
    let tileset = reader.int()?;
    let width = reader.uint()? as usize;
    let height = reader.uint()? as usize;
    let count = width
        .checked_mul(height)
        .filter(|n| *n <= 16 * 1024 * 1024)
        .ok_or_else(|| Error::new("tilemap dimensions exceed runtime limits"))?;
    let mut cells = Vec::new();
    if compressed {
        while cells.len() < count {
            let run = reader.byte()?;
            let length = if run >= 128 {
                usize::from(run & 127) + 1
            } else {
                usize::from(run)
            };
            if length > count - cells.len() || length == 0 {
                return Err(Error::new("invalid tilemap RLE run"));
            }
            if run >= 128 {
                cells.resize(cells.len() + length, reader.uint()?);
            } else {
                for _ in 0..length {
                    cells.push(reader.uint()?);
                }
            }
        }
    } else {
        if count > reader.remaining() / 4 {
            return Err(Error::new("truncated room tilemap"));
        }
        cells = (0..count).map(|_| reader.uint()).collect::<Result<_>>()?;
    }
    Ok(TileMap {
        element_id,
        tileset,
        width,
        height,
        position: [0.0, 0.0],
        cells,
        frame: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretched_tiled_backdrop_wraps_when_scrolling() {
        let mut graphics = Graphics::default();
        let mut sprite_canvas = Canvas::new(4, 2).unwrap();
        sprite_canvas.clear(Color(0x00ff_8040), 1.0);
        let sprite_id = graphics.new_sprite(sprite_canvas, [0.0, 0.0]).unwrap();

        let backdrop = Backdrop {
            element_id: 1,
            asset: sprite_id,
            legacy: false,
            visible: true,
            tiled: [true, false],
            stretch: true,
            scale: [1.0, 1.0],
            tint: u32::MAX,
            frame: 0.0,
            speed: 0.0,
            per_step: true,
        };

        let mut canvas = Canvas::new(8, 4).unwrap();
        canvas.clear(Color::BLACK, 1.0);
        // Stretched 4x2 -> 8x4, scrolled left by 5px: must tile across both halves of the viewport.
        backdrop
            .draw(&graphics, &mut canvas, [-5.0, 0.0], 0, 30.0, None)
            .unwrap();

        assert_eq!(canvas.pixel(1, 2), [0x40, 0x80, 0xff, 0xff]);
        assert_eq!(canvas.pixel(6, 2), [0x40, 0x80, 0xff, 0xff]);
    }
}
