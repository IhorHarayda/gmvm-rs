use crate::archive::{Archive, Cursor};
use crate::graphics::{Canvas, Color, Graphics, PageItem, SpriteDraw};
use crate::program::GameInfo;
use crate::render_state::default_sprite_draw;
use crate::value::FxHashMap;
use crate::{Error, Result};
use font8x8::UnicodeFonts;
use std::sync::Arc;

pub struct Glyph {
    pub rect: [u16; 4],
    pub shift: i16,
    pub offset: i16,
    kern: FxHashMap<char, i16>,
}

pub enum Font {
    Atlas {
        name: Arc<str>,
        font_name: Arc<str>,
        size: f64,
        bold: bool,
        italic: bool,
        first: u32,
        last: u32,
        height: f64,
        page: usize,
        scale: [f64; 2],
        glyphs: FxHashMap<char, Glyph>,
    },
    Sprite {
        sprite: i32,
        characters: FxHashMap<char, usize>,
        proportional: bool,
        separation: f64,
    },
}

#[derive(Clone, Copy)]
pub struct TextStyle {
    pub font: i32,
    pub horizontal: i32,
    pub vertical: i32,
    pub color: Color,
    pub alpha: f64,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font: -1,
            horizontal: 0,
            vertical: 0,
            color: Color::WHITE,
            alpha: 1.0,
        }
    }
}

pub fn load_fonts(archive: &Archive<'_>, info: &GameInfo) -> Result<Vec<Option<Font>>> {
    let pointers = archive.list(b"FONT")?;
    if pointers.is_empty() {
        return Ok(Vec::new());
    }
    let chunk_end = archive.range(b"FONT").unwrap().end;
    let mut boundaries = pointers.clone();
    boundaries.sort_unstable();
    let mut fonts = Vec::with_capacity(pointers.len());
    for pointer in pointers {
        let next = boundaries.partition_point(|&offset| offset <= pointer);
        let end = boundaries.get(next).copied().unwrap_or(chunk_end);
        let mut reader = archive.at(b"FONT", pointer)?.bounded(end - pointer)?;
        let name = archive.string(reader.pointer()?)?;
        let font_name = archive.string(reader.pointer()?)?;
        let em_size = reader.uint()?;
        let em_size = if em_size >> 31 == 1 {
            -f64::from(f32::from_bits(em_size))
        } else {
            f64::from(em_size)
        };
        let bold = reader.uint()? != 0;
        let italic = reader.uint()? != 0;
        let range_start = u32::from(reader.half()?);
        let _charset = reader.byte()?;
        let _antialias = reader.byte()?;
        let range_end = reader.uint()?;
        let page = reader.pointer()?;
        let scale = [reader.single()?, reader.single()?];
        if info.bytecode >= 17 {
            reader.skip(4)?;
        }
        let (fields, glyph_pointers) =
            glyph_table(reader, end).map_err(|err| err.context(&format!("font {name}")))?;
        let line_height = match fields.as_slice() {
            [_, height] if info.version < [2023, 2, 0, 0] || archive.has(b"FEDS") => *height,
            [_, _, height] => *height,
            _ => 0,
        };
        let mut glyphs = FxHashMap::default();
        glyphs.reserve(glyph_pointers.len());
        let mut max_height = 0;
        for (index, &pointer) in glyph_pointers.iter().enumerate() {
            let end = glyph_pointers.get(index + 1).copied().unwrap_or(end);
            let mut glyph = archive.at(b"FONT", pointer)?.bounded(end - pointer)?;
            let character = char::from_u32(u32::from(glyph.half()?));
            let rect = [glyph.half()?, glyph.half()?, glyph.half()?, glyph.half()?];
            max_height = max_height.max(rect[3]);
            let shift = glyph.half()? as i16;
            let offset = glyph.half()? as i16;
            let mut probe = glyph.clone();
            let count = usize::from(probe.half()?);
            let fits_legacy = probe
                .remaining()
                .checked_sub(count * 4)
                .is_some_and(|padding| padding < 4);
            if info.version >= [2024, 11, 0, 0] || (!fits_legacy && extended_glyph(&glyph)) {
                glyph.skip(2)?;
            }
            let count = glyph.half()? as usize;
            if count > glyph.remaining() / 4 {
                return Err(Error::new("truncated font glyph kerning table"));
            }
            let mut kern = FxHashMap::default();
            for _ in 0..count {
                let preceding = char::from_u32(u32::from(glyph.half()?));
                let amount = glyph.half()? as i16;
                if let Some(preceding) = preceding {
                    kern.insert(preceding, amount);
                }
            }
            if let Some(character) = character {
                glyphs.insert(
                    character,
                    Glyph {
                        rect,
                        shift,
                        offset,
                        kern,
                    },
                );
            }
        }
        let height = if line_height == 0 {
            em_size.max(f64::from(max_height) * scale[1])
        } else {
            f64::from(line_height)
        };
        fonts.push(Some(Font::Atlas {
            name,
            font_name,
            size: em_size,
            bold,
            italic,
            first: range_start,
            last: range_end,
            height,
            page,
            scale,
            glyphs,
        }));
    }
    Ok(fonts)
}

fn glyph_table(mut reader: Cursor<'_>, end: usize) -> Result<(Vec<u32>, Vec<usize>)> {
    let mut fields = Vec::new();
    let mut empty_table = None;
    for _ in 0..=3 {
        let mut table = reader.clone();
        let field = reader.uint()?;
        let count = field as usize;
        if count == 0 {
            empty_table = Some(fields.clone());
        } else if count <= table.remaining().saturating_sub(4) / 4 {
            table.skip(4)?;
            let data_start = table.position() + count * 4;
            let first = table.pointer()?;
            if first >= data_start && first - data_start <= 3 && end.saturating_sub(first) >= 16 {
                let mut pointers = Vec::with_capacity(count);
                pointers.push(first);
                for _ in 1..count {
                    let pointer = table.pointer()?;
                    if pointer < pointers[pointers.len() - 1] + 16
                        || end.saturating_sub(pointer) < 16
                    {
                        break;
                    }
                    pointers.push(pointer);
                }
                if pointers.len() == count {
                    return Ok((fields, pointers));
                }
            }
        }
        fields.push(field);
        if reader.remaining() < 4 {
            break;
        }
    }
    empty_table
        .map(|fields| (fields, Vec::new()))
        .ok_or_else(|| Error::new("invalid glyph pointer table"))
}

fn extended_glyph(glyph: &Cursor<'_>) -> bool {
    let mut glyph = glyph.clone();
    glyph.half().ok() == Some(0)
        && glyph.half().ok().is_some_and(|count| {
            glyph
                .remaining()
                .checked_sub(usize::from(count) * 4)
                .is_some_and(|padding| padding < 4)
        })
}

impl Graphics {
    pub fn sprite_font(
        &mut self,
        id: i32,
        characters: &str,
        proportional: bool,
        separation: f64,
    ) -> Result<i32> {
        let sprite = self
            .sprite(id)
            .ok_or_else(|| Error::new(format!("invalid font sprite {id}")))?;
        let characters = characters
            .chars()
            .take(sprite.frames.len())
            .enumerate()
            .map(|(index, ch)| (ch, index))
            .collect();
        let index = self.fonts.len();
        self.fonts.push(Some(Font::Sprite {
            sprite: id,
            characters,
            proportional,
            separation,
        }));
        Ok(index as i32)
    }

    pub fn font_height(&self, id: i32) -> f64 {
        match self.fonts.get(id as usize).and_then(Option::as_ref) {
            Some(Font::Atlas { height, .. }) => *height,
            Some(Font::Sprite { sprite, .. }) => self
                .sprite(*sprite)
                .map(|sprite| f64::from(sprite.size[1]))
                .unwrap_or(8.0),
            None => 8.0,
        }
    }

    #[inline]
    fn character_advance(
        &self,
        font: Option<&Font>,
        previous: Option<char>,
        character: char,
    ) -> f64 {
        match font {
            Some(Font::Atlas { glyphs, scale, .. }) => glyphs
                .get(&character)
                .map(|glyph| {
                    let kern = previous
                        .and_then(|previous| glyph.kern.get(&previous).copied())
                        .unwrap_or(0);
                    (f64::from(glyph.shift) + f64::from(kern)) * scale[0]
                })
                .unwrap_or(0.0),
            Some(Font::Sprite {
                sprite,
                characters,
                proportional,
                separation,
            }) => {
                let Some(sprite) = self.sprite(*sprite) else {
                    return 0.0;
                };
                let width = if *proportional {
                    characters
                        .get(&character)
                        .and_then(|index| sprite.frames.get(*index))
                        .and_then(|pointer| self.frame_size(*pointer))
                        .map(|size| size[0])
                        .filter(|&w| w > 0)
                        .unwrap_or(sprite.size[0])
                } else {
                    sprite.size[0]
                };
                f64::from(width) + separation
            }
            None => 8.0,
        }
    }

    fn line_width(&self, line: &str, id: i32) -> f64 {
        let font = self.fonts.get(id as usize).and_then(Option::as_ref);
        let mut last = None;
        let mut width = 0.0;
        for ch in line.chars() {
            width += self.character_advance(font, last, ch);
            last = Some(ch);
        }
        width
    }

    pub fn text_size(&self, text: &str, font: i32, spacing: f64, wrap: f64) -> [f64; 2] {
        let lines = self.lines(text, font, wrap);
        let line_height = if spacing >= 0.0 {
            spacing
        } else {
            self.font_height(font)
        };
        let width = lines
            .iter()
            .map(|line| self.line_width(line, font))
            .fold(0.0, f64::max);
        [
            width,
            (lines.len().saturating_sub(1) as f64) * line_height + self.font_height(font),
        ]
    }

    fn lines<'a>(&self, text: &'a str, font: i32, wrap: f64) -> Vec<&'a str> {
        let mut lines = Vec::new();
        for line in text.split('\n') {
            let mut rest = line.trim_end_matches('\r');
            if wrap <= 0.0 {
                lines.push(rest);
                continue;
            }
            while !rest.is_empty() && self.line_width(rest, font) > wrap {
                let mut count = 0.0;
                let mut last = None;
                let mut cut = 0;
                let mut whitespace = 0;
                let style = self.fonts.get(font as usize).and_then(Option::as_ref);
                for (offset, ch) in rest.char_indices() {
                    count += self.character_advance(style, last, ch);
                    if count > wrap && cut > 0 {
                        break;
                    }
                    cut = offset + ch.len_utf8();
                    if ch == ' ' {
                        whitespace = cut;
                    }
                    last = Some(ch);
                }
                let end = if whitespace > 0 { whitespace } else { cut };
                lines.push(rest[..end].trim_end());
                rest = rest[end..].trim_start();
            }
            lines.push(rest);
        }
        lines
    }

    pub fn draw_text_shaded(
        &self,
        canvas: &mut Canvas,
        text: &str,
        placement: SpriteDraw,
        style: TextStyle,
        layout: [f64; 2],
        shader: Option<&crate::shaders::PreparedShader<'_>>,
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let [spacing, wrap] = layout;
        let lines = self.lines(text, style.font, wrap);
        let line_height = if spacing >= 0.0 {
            spacing
        } else {
            self.font_height(style.font)
        };
        let height =
            line_height * lines.len().saturating_sub(1) as f64 + self.font_height(style.font);
        // Official GameMaker `draw_text_ext*` computes vertical alignment from `lines.len() * sep`
        // when an explicit `sep >= 0` is given (e.g. `sep == 0` in DELTARUNE Ch5's
        // `obj_omega_book_word` and `obj_orangeheart_bullet_word` with `fa_middle` at `y = 0`),
        // which produces `top = 0` for `sep == 0` while keeping `sep < 0` identical to `height`.
        let align_height = line_height * lines.len() as f64;
        let (sin, cos) = if placement.angle == 0.0 {
            (0.0, 1.0)
        } else {
            placement.angle.to_radians().sin_cos()
        };
        let position = |x: f64, y: f64| {
            let [x, y] = [x * placement.scale[0], y * placement.scale[1]];
            [
                placement.position[0] + x * cos + y * sin,
                placement.position[1] - x * sin + y * cos,
            ]
        };
        let top = -align_height * align(style.vertical);
        let mut y = top;
        let halign = align(style.horizontal);
        let width = if placement.gradient.is_some() {
            lines
                .iter()
                .map(|line| self.line_width(line, style.font))
                .fold(0.0, f64::max)
        } else {
            0.0
        };
        let left = -width * halign;
        let gradient = |x: f64, y: f64, [sx, sy]: [f64; 2]| {
            placement.gradient.map(|mut tint| {
                tint.rect = [(left - x) / sx, (top - y) / sy, width / sx, height / sy];
                tint
            })
        };
        let font = self.fonts.get(style.font as usize).and_then(Option::as_ref);

        // Hoist Atlas font page & decoded texture image lookup ONCE outside the character loop!
        if let Some(Font::Atlas {
            page,
            scale,
            glyphs,
            ..
        }) = font
        {
            let page_item = self
                .page_item(*page)
                .ok_or_else(|| Error::new("missing font page"))?;
            let image = self.texture_image_view(page_item.texture)?;
            let base_sx = page_item.source[0];
            let base_sy = page_item.source[1];
            let tex_id = page_item.texture;
            let draw_scale = [scale[0] * placement.scale[0], scale[1] * placement.scale[1]];
            for line in lines {
                let mut x = if halign == 0.0 {
                    0.0
                } else {
                    -self.line_width(line, style.font) * halign
                };
                let mut last = None;
                for ch in line.chars() {
                    if let Some(glyph) = glyphs.get(&ch) {
                        let kern = if glyph.kern.is_empty() {
                            0
                        } else {
                            last.and_then(|last| glyph.kern.get(&last).copied())
                                .unwrap_or(0)
                        };
                        let offset = f64::from(glyph.offset) + f64::from(kern);
                        let glyph_x = x + offset * scale[0];
                        let [gx, gy, gw, gh] = glyph.rect.map(f64::from);
                        if gw > 0.0 && gh > 0.0 {
                            let item = PageItem {
                                source: [base_sx + gx, base_sy + gy, gw, gh],
                                target: [0.0, 0.0, gw, gh],
                                texture: tex_id,
                            };
                            let draw = SpriteDraw {
                                id: -1,
                                frame: 0.0,
                                position: position(glyph_x, y),
                                scale: draw_scale,
                                angle: placement.angle,
                                blend: style.color,
                                alpha: style.alpha,
                                gradient: gradient(glyph_x, y, *scale),
                            };
                            canvas.blit_with_shader(image, &item, &draw, [0.0, 0.0], shader);
                        }
                        x += (f64::from(glyph.shift) + f64::from(kern)) * scale[0];
                    }
                    last = Some(ch);
                }
                y += line_height;
            }
            return Ok(());
        }

        let mut fallback = if font.is_none() {
            Some(Canvas::new(8, 8)?)
        } else {
            None
        };
        for line in lines {
            let mut x = if halign == 0.0 {
                0.0
            } else {
                -self.line_width(line, style.font) * halign
            };
            let mut last = None;
            for ch in line.chars() {
                match font {
                    Some(Font::Sprite {
                        sprite,
                        characters,
                        proportional,
                        ..
                    }) => {
                        if let Some(index) = characters.get(&ch) {
                            let mut draw = default_sprite_draw(position(x, y));
                            draw.scale = placement.scale;
                            draw.angle = placement.angle;
                            draw.id = *sprite;
                            draw.frame = *index as f64;
                            draw.blend = style.color;
                            draw.alpha = style.alpha;
                            draw.gradient = gradient(x, y, [1.0; 2]);
                            self.draw_font_sprite_shaded(canvas, &draw, *proportional, shader)?;
                        }
                    }
                    None => {
                        if let Some(bitmap) = font8x8::BASIC_FONTS
                            .get(ch)
                            .or_else(|| font8x8::BASIC_FONTS.get('?'))
                        {
                            let glyph = fallback.as_mut().unwrap();
                            glyph.clear(Color::BLACK, 0.0);
                            let pixels = glyph.pixels_mut();
                            for (row, bits) in bitmap.iter().enumerate() {
                                for col in 0..8 {
                                    if bits & (1 << col) != 0 {
                                        let off = (row * 8 + col) * 4;
                                        pixels[off..off + 4].copy_from_slice(&[255, 255, 255, 255]);
                                    }
                                }
                            }
                            let draw = SpriteDraw {
                                position: position(x, y),
                                blend: style.color,
                                alpha: style.alpha,
                                gradient: gradient(x, y, [1.0; 2]),
                                ..placement
                            };
                            canvas.draw_canvas_shaded(glyph, &draw, shader);
                        }
                    }
                    _ => unreachable!(),
                }
                x += self.character_advance(font, last, ch);
                last = Some(ch);
            }
            y += line_height;
        }
        Ok(())
    }
}

#[inline(always)]
fn align(value: i32) -> f64 {
    match value {
        1 => 0.5,
        2 => 1.0,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lts_line_height_field_does_not_hide_the_glyph_table() {
        let mut bytes = Vec::new();
        for word in [0_u32, 0, 0, 1, 20] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&[0; 16]);
        let reader = Cursor::new(&bytes, 0, bytes.len()).unwrap();
        assert_eq!(
            glyph_table(reader, bytes.len()).unwrap(),
            (vec![0, 0, 0], vec![20])
        );
    }

    #[test]
    fn draw_text_ext_zero_sep_valign_middle_starts_at_y() {
        let graphics = Graphics::default();
        let style = TextStyle {
            font: -1,
            horizontal: 1, // fa_center
            vertical: 1,   // fa_middle
            color: Color::WHITE,
            alpha: 1.0,
        };
        // Explicit sep = 0 with fa_middle at y = 0 (matches DELTARUNE Ch5 obj_omega_book_word):
        // must draw the full 8px fallback glyph inside y = 0..8 without clipping the top half.
        let mut canvas = Canvas::new(32, 16).unwrap();
        let placement = SpriteDraw {
            id: -1,
            frame: 0.0,
            position: [16.0, 0.0],
            scale: [1.0, 1.0],
            angle: 0.0,
            blend: Color::WHITE,
            alpha: 1.0,
            gradient: None,
        };
        graphics
            .draw_text_shaded(
                &mut canvas,
                "A",
                placement.clone(),
                style,
                [0.0, 140.0],
                None,
            )
            .unwrap();
        let rows_with_pixels: Vec<i32> = (0..16)
            .filter(|&y| (0..32).any(|x| canvas.pixel(x, y)[3] > 0))
            .collect();
        assert_eq!(
            rows_with_pixels,
            vec![0, 1, 2, 3, 4, 5, 6],
            "sep=0 with fa_middle must not shift the top half of glyphs above y=0"
        );

        // Default sep = -1 with fa_middle at y = 8 must still center vertically (y = 4..12).
        let mut centered = Canvas::new(32, 16).unwrap();
        let centered_placement = SpriteDraw {
            position: [16.0, 8.0],
            ..placement
        };
        graphics
            .draw_text_shaded(
                &mut centered,
                "A",
                centered_placement,
                style,
                [-1.0, -1.0],
                None,
            )
            .unwrap();
        let centered_rows: Vec<i32> = (0..16)
            .filter(|&y| (0..32).any(|x| centered.pixel(x, y)[3] > 0))
            .collect();
        assert_eq!(centered_rows, vec![4, 5, 6, 7, 8, 9, 10]);
    }
}
