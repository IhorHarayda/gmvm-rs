use crate::shaders::LUT512_TABLES;
use super::*;
    use crate::render_state::default_sprite_draw;

    #[test]
    fn gamemaker_qoi_pixels_survive_bzip2_texture_wrapping() {
        let mut qoi = b"fioq\x02\0\x01\0\x03\0\0\0".to_vec();
        qoi.extend([0xf8, 255, 0x40]);
        let expected = [255, 0, 0, 255, 255, 0, 0, 255];
        assert_eq!(decode_texture(&qoi).unwrap().rgba, expected);
        let mut wrapped = b"2zoq\x02\0\x01\0".to_vec();
        wrapped.extend_from_slice(&(qoi.len() as u32).to_le_bytes());
        let mut compressor = bzip2::write::BzEncoder::new(wrapped, bzip2::Compression::fast());
        compressor.write_all(&qoi).unwrap();
        let wrapped = compressor.finish().unwrap();
        let image = decode_texture(&wrapped).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, expected);
        assert!(decode_texture(&qoi[..qoi.len() - 1]).is_err());
    }

    #[test]
    fn view_projection_clips_geometry_and_gui_can_use_its_own_coordinates() {
        let mut canvas = Canvas::new(8, 4).unwrap();
        let port = [4.0, 0.0, 4.0, 4.0];
        canvas.set_projection(Projection::view([10.0, 20.0, 2.0, 2.0], port, 0.0), port);
        canvas.rectangle([9.0, 20.0], [12.0, 21.0], false, Color::WHITE, 1.0);
        assert_eq!(canvas.pixel(3, 0), [0, 0, 0, 0]);
        assert_eq!(canvas.pixel(4, 1), [255; 4]);
        assert_eq!(canvas.pixel(7, 2), [0, 0, 0, 0]);

        canvas.reset_projection();
        let mut graphics = Graphics::default();
        let mut image = Canvas::new(1, 1).unwrap();
        image.clear(Color(0xff), 1.0);
        let id = graphics.new_sprite(image, [3.0, 3.0]).unwrap();
        let mut draw = default_sprite_draw([0.0, 0.0]);
        draw.id = id;
        draw.scale = [2.0, 2.0];
        graphics
            .draw_part(&mut canvas, [0.0, 0.0, 1.0, 1.0], &draw)
            .unwrap();
        assert_eq!(canvas.pixel(1, 1), [255, 0, 0, 255]);
        assert_eq!(canvas.pixel(2, 1), [0, 0, 0, 0]);
    }

    #[test]
    fn surface_blending_supports_separate_alpha_and_no_diagonal_seam() {
        let mut canvas = Canvas::new(2, 2).unwrap();
        canvas.raster.factors = [5, 6, 2, 6];
        canvas.polygon(
            [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
            [[255, 0, 0, 128]; 4],
            false,
        );
        assert!(canvas.pixels.chunks_exact(4).all(|p| p == [128, 0, 0, 128]));
        canvas.raster.blend = false;
        canvas.raster.color_mask = [false, true, true, false];
        canvas.plot(0, 0, [0, 240, 200, 0]);
        assert_eq!(canvas.pixel(0, 0), [128, 240, 200, 128]);
    }

    #[test]
    fn solid_fog_tint_preserves_sprite_transparency() {
        let mut canvas = Canvas::new(2, 1).unwrap();
        canvas.raster.fog = Some(([255, 0, 0, 255], 255));
        canvas.plot(0, 0, [255, 255, 255, 0]);
        canvas.plot(1, 0, [255, 255, 255, 128]);
        assert_eq!(canvas.pixel(0, 0), [0, 0, 0, 0]);
        assert_eq!(canvas.pixel(1, 0), [128, 0, 0, 64]);
    }

    #[test]
    fn linear_atlas_sampling_stays_inside_the_sprite_region() {
        let atlas = ImageView {
            width: 3,
            height: 1,
            rgba: &[255, 0, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255],
        };
        let region = [0.0, 0.0, 2.0, 1.0];
        assert_eq!(
            atlas.sample([1.0, 0.5], region, true),
            Some([128, 0, 128, 255])
        );
        assert_eq!(
            atlas.sample([1.9, 0.5], region, true),
            Some([0, 0, 255, 255])
        );
        assert_eq!(
            atlas.sample([1.0, 0.5], region, false),
            Some([0, 0, 255, 255])
        );
    }

    #[test]
    fn primitive_texture_subregion_vs_full_page() {
        // 4x2 atlas: left 2x2 is red, right 2x2 is blue.
        let mut rgba = vec![0u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 0..4 {
                let i = (y * 4 + x) * 4;
                rgba[i..i + 4].copy_from_slice(if x < 2 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let atlas = ImageView {
            width: 4,
            height: 2,
            rgba: &rgba,
        };
        let quad = [
            PrimitiveVertex {
                position: [0.0, 0.0, 0.0],
                uv: [0.0, 0.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [4.0, 0.0, 0.0],
                uv: [1.0, 0.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [0.0, 2.0, 0.0],
                uv: [0.0, 1.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [4.0, 2.0, 0.0],
                uv: [1.0, 1.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
        ];

        // Subregion [2, 0, 2, 2] (draw_primitive_end / sprite_get_texture): entire quad is blue.
        let mut sub_canvas = Canvas::new(4, 2).unwrap();
        sub_canvas.draw_primitives_shaded(5, &quad, Some((atlas, [2.0, 0.0, 2.0, 2.0])), None);
        assert_eq!(sub_canvas.pixel(0, 0), [0, 0, 255, 255]);
        assert_eq!(sub_canvas.pixel(3, 1), [0, 0, 255, 255]);

        // Full page [0, 0, 4, 2] (vertex_submit): left is red, right is blue.
        let mut full_canvas = Canvas::new(4, 2).unwrap();
        full_canvas.draw_primitives_shaded(5, &quad, Some((atlas, [0.0, 0.0, 4.0, 2.0])), None);
        assert_eq!(full_canvas.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(full_canvas.pixel(3, 1), [0, 0, 255, 255]);
    }

    #[test]
    fn fast_blit_paths_match_reference_raster_state() {
        // Test subtract (full mask + alpha_only_mask), 1:1, and exact 2x paired-row blits
        // across transparent, semi-transparent, opaque, additive, alpha-tinted, and color-tinted pixels.
        let src_w = 11u32;
        let src_h = 5u32;
        let mut src = Canvas::new(src_w, src_h).unwrap();
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * src_w as usize + x) * 4;
                let a = match (x + y * 3) % 5 {
                    0 => 0,
                    1 => 255,
                    2 => 128,
                    3 => 255,
                    _ => 63,
                };
                src.pixels[i..i + 4].copy_from_slice(&[
                    ((x * 29 + y * 53) & 255) as u8,
                    ((x * 71 + y * 17) & 255) as u8,
                    ((x * 13 + y * 97) & 255) as u8,
                    a,
                ]);
            }
        }
        let make_bg = |w: u32, h: u32| -> Canvas {
            let mut c = Canvas::new(w, h).unwrap();
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    // Mix uniform 2x2 blocks and varied pixels to exercise both blend_over_2x2 branches.
                    let bx = if y < 4 { x / 2 } else { x };
                    let by = if y < 4 { y / 2 } else { y };
                    c.pixels[i..i + 4].copy_from_slice(&[
                        ((bx * 41 + 20) & 255) as u8,
                        ((by * 67 + 40) & 255) as u8,
                        (((bx + by) * 31 + 10) & 255) as u8,
                        220,
                    ]);
                }
            }
            c
        };

        let configs: &[(i32, [bool; 4], bool, [f64; 2], Color, f64, [f64; 2])] = &[
            (0, [true; 4], true, [1.0, 1.0], Color::WHITE, 1.0, [0.0, 0.0]),
            (0, [true; 4], true, [1.0, 1.0], Color::WHITE, 0.6, [0.0, 0.0]),
            (0, [true; 4], true, [1.0, 1.0], Color(0x80c040), 0.75, [0.0, 0.0]),
            (1, [true; 4], true, [1.0, 1.0], Color::WHITE, 0.8, [0.0, 0.0]),
            (3, [true; 4], true, [1.0, 1.0], Color::WHITE, 1.0, [0.0, 0.0]),
            (3, [false, false, false, true], true, [1.0, 1.0], Color::WHITE, 0.8, [0.0, 0.0]),
            (3, [true; 4], true, [2.0, 2.0], Color(0x90a0b0), 0.7, [-1.0, -1.0]),
            (3, [false, false, false, true], true, [2.0, 2.0], Color::WHITE, 1.0, [1.0, 0.0]),
            (0, [true; 4], true, [2.0, 2.0], Color::WHITE, 1.0, [-1.0, -1.0]),
            (0, [true; 4], false, [2.0, 2.0], Color::WHITE, 1.0, [1.0, 1.0]),
            (0, [true; 4], true, [2.0, 2.0], Color::WHITE, 0.55, [1.0, 0.0]),
            (0, [true; 4], true, [2.0, 2.0], Color(0x5090d0), 0.7, [0.0, 1.0]),
            (1, [true; 4], true, [2.0, 2.0], Color(0xff8040), 0.9, [1.0, 1.0]),
        ];

        for &(bm, mask, blend_en, scale, tint, alpha, pos) in configs {
            let (dw, dh) = (25u32, 13u32);
            let mut fast = make_bg(dw, dh);
            fast.raster.set_blend_mode(bm);
            fast.raster.color_mask = mask;
            fast.raster.blend = blend_en;
            let mut draw = default_sprite_draw(pos);
            draw.scale = scale;
            draw.blend = tint;
            draw.alpha = alpha;
            fast.draw_canvas_shaded(&src, &draw, None);

            // Reference: force general path using a tiny non-zero alpha_test? No, alpha_test skips a==0;
            // instead use RasterState::write directly per pixel with the exact same nearest sampling.
            let mut expected = make_bg(dw, dh);
            expected.raster = fast.raster;
            let b_rgba = tint.rgba(alpha);
            for y in 0..dh as i32 {
                let sy = ((f64::from(y) + 0.5 - pos[1]) / scale[1]).floor() as i32;
                if sy < 0 || sy >= src_h as i32 {
                    continue;
                }
                for x in 0..dw as i32 {
                    let sx = ((f64::from(x) + 0.5 - pos[0]) / scale[0]).floor() as i32;
                    if sx < 0 || sx >= src_w as i32 {
                        continue;
                    }
                    let s = src.pixel(sx, sy);
                    let rgba = [
                        div255(u32::from(s[0]) * u32::from(b_rgba[0])),
                        div255(u32::from(s[1]) * u32::from(b_rgba[1])),
                        div255(u32::from(s[2]) * u32::from(b_rgba[2])),
                        div255(u32::from(s[3]) * u32::from(b_rgba[3])),
                    ];
                    let off = (y as usize * dw as usize + x as usize) * 4;
                    expected.raster.write(&mut expected.pixels[off..off + 4], rgba);
                }
            }
            assert_eq!(
                fast.pixels, expected.pixels,
                "mismatch for bm={bm} mask={mask:?} blend={blend_en} scale={scale:?} alpha={alpha} pos={pos:?}"
            );
        }
    }

    #[test]
    fn fast_shader_paths_match_shade_pixel_reference() {
        // Test ShadowBlend (1:1 & 2x), ForceColour, PalSwapper, and Lut512 persistent cache +
        // duplicate-row / 2-pixel pair fast path against reference shade_pixel + RasterState::write.
        let mut src = Canvas::new(11, 6).unwrap();
        for y in 0..6usize {
            let src_y = if y == 1 || y == 3 { y - 1 } else { y }; // duplicate rows to test copy_within
            for x in 0..11usize {
                let i = (y * 11 + x) * 4;
                let a = if y < 4 {
                    255
                } else {
                    match x % 4 {
                        0 => 0,
                        1 => 255,
                        2 => 140,
                        _ => 255,
                    }
                };
                // Repeat pairs on even/odd x to hit both p0==p1 and p0!=p1 paths
                let bx = if x < 6 { x / 2 } else { x };
                src.pixels[i..i + 4].copy_from_slice(&[
                    ((bx * 37 + src_y * 43 + 10) & 255) as u8,
                    ((bx * 19 + src_y * 71 + 20) & 255) as u8,
                    ((bx * 61 + src_y * 23 + 30) & 255) as u8,
                    a,
                ]);
            }
        }

        let make_bg = |w: u32, h: u32| -> Canvas {
            let mut c = Canvas::new(w, h).unwrap();
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    let bx = if y < 6 { x / 2 } else { x };
                    let by = if y < 6 { y / 2 } else { y };
                    c.pixels[i..i + 4].copy_from_slice(&[
                        ((bx * 23 + 50) & 255) as u8,
                        ((by * 47 + 80) & 255) as u8,
                        (((bx + by) * 17 + 110) & 255) as u8,
                        255,
                    ]);
                }
            }
            c
        };

        // 1. ShadowBlend (1:1 and 2x), ForceColour, PalSwapper
        let shaders: Vec<(PreparedShader<'_>, [f64; 2], f64)> = vec![
            (PreparedShader::ShadowBlend { col: [40, 20, 70, 140] }, [1.0, 1.0], 1.0),
            (PreparedShader::ShadowBlend { col: [40, 20, 70, 140] }, [2.0, 2.0], 1.0),
            (PreparedShader::ShadowBlend { col: [40, 20, 70, 255] }, [2.0, 2.0], 0.6),
            (PreparedShader::ForceColour { rgb: [210, 95, 45] }, [2.0, 2.0], 0.7),
            (
                PreparedShader::PalSwapper {
                    entries: vec![
                        (src.pixel(0, 0), [250, 10, 20, 255]),
                        (src.pixel(4, 2), [10, 240, 30, 200]),
                    ],
                },
                [1.0, 1.0],
                0.85,
            ),
        ];

        for (shader, scale, alpha) in &shaders {
            let (dw, dh) = (25u32, 14u32);
            let mut fast = make_bg(dw, dh);
            let mut draw = default_sprite_draw([1.0, 0.0]);
            draw.scale = *scale;
            draw.alpha = *alpha;
            fast.draw_canvas_shaded(&src, &draw, Some(shader));

            let mut expected = make_bg(dw, dh);
            let tint = draw.blend.rgba(*alpha);
            for y in 0..dh as i32 {
                let sy = ((f64::from(y) + 0.5) / scale[1]).floor() as i32;
                if sy < 0 || sy >= 6 {
                    continue;
                }
                for x in 0..dw as i32 {
                    let sx = ((f64::from(x) + 0.5 - 1.0) / scale[0]).floor() as i32;
                    if sx < 0 || sx >= 11 {
                        continue;
                    }
                    let base = src.pixel(sx, sy);
                    if let Some(rgba) = shader.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [0.0, 0.0],
                        frag_coord: [0.0, 0.0],
                        world_pos: [0.0, 0.0],
                        normal: [0.0, 0.0, 1.0],
                        base_img: None,
                        linear: false,
                    }) {
                        let off = (y as usize * dw as usize + x as usize) * 4;
                        expected.raster.write(&mut expected.pixels[off..off + 4], rgba);
                    }
                }
            }
            assert_eq!(fast.pixels, expected.pixels, "shader fast path mismatch for scale={scale:?} alpha={alpha}");
        }

        // 2. Lut512 persistent cache across repeated calls, strength changes, and LUT data changes
        let mut lut_rgba = vec![0u8; 512 * 512 * 4];
        for b_slice in 0..64usize {
            let bx = (b_slice % 8) * 64;
            let by = (b_slice / 8) * 64;
            let bv = ((b_slice * 255 + 31) / 63) as u8;
            for g in 0..64usize {
                let gv = ((g * 255 + 31) / 63) as u8;
                for r in 0..64usize {
                    let rv = ((r * 255 + 31) / 63) as u8;
                    let idx = ((by + g) * 512 + (bx + r)) * 4;
                    lut_rgba[idx] = rv.saturating_add(20);
                    lut_rgba[idx + 1] = gv / 2;
                    lut_rgba[idx + 2] = 255 - bv / 2;
                    lut_rgba[idx + 3] = 255;
                }
            }
        }
        for &(strength, mutate_lut) in &[(1.0f32, false), (1.0f32, false), (0.5f32, false), (1.0f32, true)] {
            if mutate_lut {
                for p in lut_rgba.chunks_exact_mut(4) {
                    p[0] = 255 - p[0];
                }
            }
            let lut_view = ImageView {
                width: 512,
                height: 512,
                rgba: &lut_rgba,
            };
            let shader = PreparedShader::Lut {
                strength,
                tex: crate::shaders::ShaderImage::Borrowed(lut_view),
                region: [0.0, 0.0, 512.0, 512.0],
            };
            let mut fast = make_bg(11, 6);
            let draw = default_sprite_draw([0.0, 0.0]);
            fast.draw_canvas_shaded(&src, &draw, Some(&shader));

            let mut expected = make_bg(11, 6);
            let s256 = (strength.clamp(0.0, 1.0) * 256.0).round() as u32;
            let inv_s256 = 256 - s256;
            for y in 0..6usize {
                for x in 0..11usize {
                    let base = src.pixel(x as i32, y as i32);
                    let l = LUT512_TABLES.sample_rgb(&lut_rgba, base[0], base[1], base[2]);
                    let m = if s256 >= 256 {
                        l
                    } else {
                        [
                            ((u32::from(base[0]) * inv_s256 + u32::from(l[0]) * s256 + 128) >> 8) as u8,
                            ((u32::from(base[1]) * inv_s256 + u32::from(l[1]) * s256 + 128) >> 8) as u8,
                            ((u32::from(base[2]) * inv_s256 + u32::from(l[2]) * s256 + 128) >> 8) as u8,
                        ]
                    };
                    let off = (y * 11 + x) * 4;
                    expected.raster.write(&mut expected.pixels[off..off + 4], [m[0], m[1], m[2], base[3]]);
                }
            }
            assert_eq!(
                fast.pixels, expected.pixels,
                "Lut512 fast path mismatch for strength={strength} mutate_lut={mutate_lut}"
            );
        }
    }

    #[test]
    fn half_pixel_aligned_glyph_blit_preserves_every_scanline() {
        let mut atlas_rgba = vec![0u8; 256 * 256 * 4];
        for y in 0..256usize {
            for x in 0..256usize {
                let off = (y * 256 + x) * 4;
                atlas_rgba[off] = x as u8;
                atlas_rgba[off + 1] = y as u8;
                atlas_rgba[off + 2] = 200;
                atlas_rgba[off + 3] = 255;
            }
        }
        let atlas = ImageView {
            width: 256,
            height: 256,
            rgba: &atlas_rgba,
        };
        let cam = [1600.0, 1086.0, 640.0, 480.0];

        // 1:1 axis-aligned fast path, general gradient path, and shaded fast path
        // across non-power-of-two glyph sizes and half-pixel world coordinates
        // (matching Ch5 battle speech bubbles such as writingy = 1304.5).
        for &(gw, gh) in &[(7, 9), (11, 14), (13, 15), (9, 17)] {
            let sx = 100.0;
            let sy = 71.0;
            let page = PageItem {
                source: [sx, sy, gw as f64, gh as f64],
                target: [0.0, 0.0, gw as f64, gh as f64],
                texture: 0,
            };
            for dy in [0, 3, 17, 118, 218, 307] {
                let pos_x = cam[0] + 300.5;
                let pos_y = cam[1] + dy as f64 + 0.5;
                for mode in 0..3 {
                    let mut canvas = Canvas::new(640, 480).unwrap();
                    let viewport = [0.0, 0.0, 640.0, 480.0];
                    canvas.set_projection(Projection::view(cam, viewport, 0.0), viewport);
                    let mut style = default_sprite_draw([pos_x, pos_y]);
                    if mode == 1 {
                        style.gradient = Some(Gradient {
                            rect: [0.0, 0.0, gw as f64, gh as f64],
                            colors: [Color(0xFF_FF_FF); 4],
                        });
                    }
                    let shader = PreparedShader::ForceFullAlpha;
                    canvas.blit_with_shader(
                        atlas,
                        &page,
                        &style,
                        [0.0, 0.0],
                        (mode == 2).then_some(&shader),
                    );
                    for row in 0..gh {
                        for col in 0..gw {
                            let px = canvas.pixel(300 + col, dy + row);
                            assert_eq!(
                                px,
                                [(100 + col) as u8, (71 + row) as u8, 200, 255],
                                "mismatch at mode={mode} size=({gw}x{gh}) dy={dy} cell=({col},{row})"
                            );
                        }
                    }
                    // Verify no stray pixels outside the glyph rect
                    if dy > 0 {
                        assert_eq!(canvas.pixel(300, dy - 1), [0, 0, 0, 0]);
                    }
                    assert_eq!(canvas.pixel(300, dy + gh), [0, 0, 0, 0]);
                }
            }
        }

        // 2x viewport projection at half-pixel coordinates (every source row maps to exactly 2 rows)
        let page = PageItem {
            source: [100.0, 71.0, 11.0, 14.0],
            target: [0.0, 0.0, 11.0, 14.0],
            texture: 0,
        };
        let mut canvas2x = Canvas::new(1280, 960).unwrap();
        let viewport2x = [0.0, 0.0, 1280.0, 960.0];
        canvas2x.set_projection(Projection::view(cam, viewport2x, 0.0), viewport2x);
        let style = default_sprite_draw([cam[0] + 300.5, cam[1] + 218.5]);
        canvas2x.blit(atlas, &page, &style, [0.0, 0.0]);
        for row in 0..14 {
            for sub in 0..2 {
                let y = 218 * 2 + 1 + row * 2 + sub;
                for col in 0..11 {
                    let x = 300 * 2 + 1 + col * 2;
                    assert_eq!(
                        canvas2x.pixel(x, y),
                        [(100 + col) as u8, (71 + row) as u8, 200, 255],
                        "2x mismatch at row={row} sub={sub} col={col}"
                    );
                }
            }
        }

        // Horizontally flipped half-pixel glyph blit
        let mut flipped = Canvas::new(640, 480).unwrap();
        let viewport = [0.0, 0.0, 640.0, 480.0];
        flipped.set_projection(Projection::view(cam, viewport, 0.0), viewport);
        let mut fstyle = default_sprite_draw([cam[0] + 300.5, cam[1] + 218.5]);
        fstyle.scale = [-1.0, 1.0];
        flipped.blit(atlas, &page, &fstyle, [0.0, 0.0]);
        for row in 0..14 {
            for col in 0..11 {
                let px = flipped.pixel(300 - col, 218 + row);
                assert_eq!(
                    px,
                    [(100 + col) as u8, (71 + row) as u8, 200, 255],
                    "flipped mismatch at row={row} col={col}"
                );
            }
        }
    }

    #[test]
    fn tower_shader_fast_path_matches_shade_pixel_reference() {
        let mut src = Canvas::new(16, 12).unwrap();
        for y in 0..12i32 {
            for x in 0..16i32 {
                let alpha = if (x + y) % 5 == 0 {
                    0
                } else if (x + y) % 3 == 0 {
                    160
                } else {
                    255
                };
                src.plot(x, y, [(x * 15) as u8, (y * 20) as u8, 120, alpha]);
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: src.pixels(),
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };
        for face in [0, 1] {
            for blend_enabled in [false, true] {
                let shader = PreparedShader::Tower {
                    rotation: 0.25,
                    height: 0.15,
                    scale: 1.0,
                    texel_x: 16.0,
                    face,
                    blend_col: [0.2, 0.4, 0.8],
                };
                let mut fast = Canvas::new(24, 18).unwrap();
                let mut slow = Canvas::new(24, 18).unwrap();
                for y in 0..18i32 {
                    for x in 0..24i32 {
                        let bg = [30, 50, 70, 255];
                        fast.plot(x, y, bg);
                        slow.plot(x, y, bg);
                    }
                }
                fast.raster.blend = blend_enabled;
                slow.raster.blend = blend_enabled;
                let style = default_sprite_draw([2.0, 2.0]);
                fast.blit_shaded(img, &page, &style, [0.0, 0.0], &shader);
                for y in 2..14usize {
                    for x in 2..18usize {
                        let sx = (x - 2) as f64 + 0.5;
                        let sy = (y - 2) as f64 + 0.5;
                        let base = img.sample([sx, sy], page.source, false).unwrap();
                        if let Some(rgba) = shader.shade_pixel(ShadeInput {
                            base,
                            tint: [255, 255, 255, 255],
                            atlas_uv: [sx / 16.0, sy / 12.0],
                            frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                            world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y * 24 + x) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
                for y in 0..18i32 {
                    for x in 0..24i32 {
                        let a = fast.pixel(x, y);
                        let b = slow.pixel(x, y);
                        for c in 0..4 {
                            assert!(
                                (i32::from(a[c]) - i32::from(b[c])).abs() <= 1,
                                "Tower mismatch face={face} blend={blend_enabled} at ({x},{y}) ch={c}: fast={a:?} ref={b:?}"
                            );
                        }
                    }
                }
            }
        }

        // Also test large tinted 2x Tower draw (exercises paired-row + parallel_pool path!)
        let mut src_big = Canvas::new(128, 128).unwrap();
        for y in 0..128i32 {
            for x in 0..128i32 {
                let a = if (x + y * 3) % 4 == 0 { 0 } else if (x * 7 + y) % 9 == 0 { 140 } else { 255 };
                src_big.plot(x, y, [(x * 2) as u8, (y * 2) as u8, ((x ^ y) as u8), a]);
            }
        }
        let img_big = ImageView { width: 128, height: 128, rgba: src_big.pixels() };
        let page_big = PageItem { source: [0.0, 0.0, 128.0, 128.0], target: [0.0, 0.0, 128.0, 128.0], texture: 0 };
        let shader_big = PreparedShader::Tower {
            rotation: 0.42,
            height: -0.35,
            scale: 1.5,
            texel_x: 128.0,
            face: 0,
            blend_col: [0.15, 0.35, 0.55],
        };
        let mut fast_big = Canvas::new(160, 256).unwrap();
        let mut slow_big = Canvas::new(160, 256).unwrap();
        for y in 0..256i32 {
            for x in 0..160i32 {
                let bg = [18, 28, 42, 255];
                fast_big.plot(x, y, bg);
                slow_big.plot(x, y, bg);
            }
        }
        let mut style_big = default_sprite_draw([0.0, 0.0]);
        style_big.scale = [1.25, 2.0];
        style_big.blend = Color(0x00C09060); // R=0x60, G=0x90, B=0xC0 tinted!
        fast_big.blit_shaded(img_big, &page_big, &style_big, [0.0, 0.0], &shader_big);
        let tint_big = style_big.blend.rgba(1.0);
        for y in 0..256usize {
            let sy = (y as f64 + 0.5) / 2.0;
            for x in 0..160usize {
                let sx = (x as f64 + 0.5) / 1.25;
                let base = img_big.sample([sx, sy], page_big.source, false).unwrap();
                if let Some(rgba) = shader_big.shade_pixel(ShadeInput {
                    base,
                    tint: tint_big,
                    atlas_uv: [sx / 128.0, sy / 128.0],
                    frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                    world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                    normal: [0.0, 0.0, 1.0],
                    base_img: Some(img_big),
                    linear: false,
                }) {
                    let off = (y * 160 + x) * 4;
                    slow_big.raster.write(&mut slow_big.pixels[off..off + 4], rgba);
                }
            }
        }
        for y in 0..256i32 {
            for x in 0..160i32 {
                let a = fast_big.pixel(x, y);
                let b = slow_big.pixel(x, y);
                for c in 0..4 {
                    assert!(
                        (i32::from(a[c]) - i32::from(b[c])).abs() <= 1,
                        "Tower big/parallel mismatch at ({x},{y}) ch={c}: fast={a:?} ref={b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn castlereflect_and_solid_fog_fast_paths_match_reference() {
        use crate::shaders::ShaderImage;

        let mut tile = Canvas::new(20, 14).unwrap();
        let mut obj = Canvas::new(20, 14).unwrap();
        let mut mask = Canvas::new(20, 14).unwrap();
        for y in 0..14i32 {
            for x in 0..20i32 {
                let ta = if (x + y) % 3 == 0 { 0 } else { 200 };
                tile.plot(x, y, [40 + (x * 8) as u8, 60 + (y * 10) as u8, 120, ta]);
                let oa = if (x * 2 + y) % 5 == 0 { 220 } else { 0 };
                obj.plot(x, y, [210, 90, 50, oa]);
                let ma = if x < 4 { 255 } else if x < 10 { 128 } else { 0 };
                mask.plot(x, y, [0, 0, 0, ma]);
            }
        }
        let tile_img = ImageView { width: 20, height: 14, rgba: tile.pixels() };
        let page = PageItem { source: [0.0, 0.0, 20.0, 14.0], target: [0.0, 0.0, 20.0, 14.0], texture: 0 };
        let shader_lb = PreparedShader::CastleReflectLayerBlend {
            obj_tex: Some(ShaderImage::Borrowed(ImageView { width: 20, height: 14, rgba: obj.pixels() })),
            mask_tex: Some(ShaderImage::Borrowed(ImageView { width: 20, height: 14, rgba: mask.pixels() })),
            obj_uvs: [0.0, 0.0, 1.0, 1.0],
            tile_uvs: [0.0, 0.0, 1.0, 1.0],
            mask_uvs: [0.0, 0.0, 1.0, 1.0],
            bounds: [0.0, 0.0, 1.0, 1.0],
        };
        for mode in [0i32, 1, -1] {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let bg = [25, 35, 45, 200];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            if mode < 0 {
                fast.raster.blend = false;
                slow.raster.blend = false;
            } else {
                fast.raster.set_blend_mode(mode);
                slow.raster.set_blend_mode(mode);
            }
            let mut style = default_sprite_draw([2.0, 2.0]);
            style.alpha = 0.8;
            fast.blit_shaded(tile_img, &page, &style, [0.0, 0.0], &shader_lb);
            let tint = style.blend.rgba(style.alpha);
            for y in 2..16usize {
                for x in 2..22usize {
                    let sx = (x - 2) as f64 + 0.5;
                    let sy = (y - 2) as f64 + 0.5;
                    let base = tile_img.sample([sx, sy], page.source, false).unwrap();
                    if let Some(rgba) = shader_lb.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [sx / 20.0, sy / 14.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(tile_img),
                        linear: false,
                    }) {
                        let off = (y * 24 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            (i32::from(a[c]) - i32::from(b[c])).abs() <= 2,
                            "CastleReflectLB mismatch mode={mode} at ({x},{y}) ch={c}: fast={a:?} ref={b:?}"
                        );
                    }
                }
            }
        }

        // Solid-fog fast path (1:1, flipped -1:1, upscaled 2x, blend on/off) vs reference RasterState::write
        for (scale, blend_enabled, alpha) in [
            ([1.0, 1.0], true, 1.0),
            ([-1.0, 1.0], true, 0.7),
            ([2.0, 2.0], true, 1.0),
            ([1.0, 1.0], false, 0.6),
        ] {
            let mut fast = Canvas::new(48, 36).unwrap();
            let mut slow = Canvas::new(48, 36).unwrap();
            for y in 0..36i32 {
                for x in 0..48i32 {
                    let bg = [60, 80, 100, 255];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            fast.raster.blend = blend_enabled;
            slow.raster.blend = blend_enabled;
            fast.raster.fog = Some(([10, 25, 40, 255], 255));
            slow.raster.fog = Some(([10, 25, 40, 255], 255));
            let pos = if scale[0] < 0.0 { [24.0, 2.0] } else { [2.0, 2.0] };
            let mut style = default_sprite_draw(pos);
            style.scale = scale;
            style.alpha = alpha;
            fast.blit(tile_img, &page, &style, [0.0, 0.0]);
            let tint = style.blend.rgba(alpha);
            for y in 0..36usize {
                for x in 0..48usize {
                    let lx = (x as f64 + 0.5 - pos[0]) / scale[0];
                    let ly = (y as f64 + 0.5 - pos[1]) / scale[1];
                    if (0.0..20.0).contains(&lx) && (0.0..14.0).contains(&ly) {
                        let s = tile_img.sample([lx, ly], page.source, false).unwrap();
                        let rgba = [
                            div255(u32::from(s[0]) * u32::from(tint[0])),
                            div255(u32::from(s[1]) * u32::from(tint[1])),
                            div255(u32::from(s[2]) * u32::from(tint[2])),
                            div255(u32::from(s[3]) * u32::from(tint[3])),
                        ];
                        let off = (y * 48 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..36i32 {
                for x in 0..48i32 {
                    assert_eq!(
                        fast.pixel(x, y),
                        slow.pixel(x, y),
                        "solid_fog mismatch scale={scale:?} blend={blend_enabled} alpha={alpha} at ({x},{y})"
                    );
                }
            }
        }
    }

    #[test]
    fn palette_mapper_forcecolour_add_and_ripple_rect_match_reference() {
        let mut src = Canvas::new(16, 12).unwrap();
        let palette_in = [[20, 40, 60], [100, 150, 200], [220, 180, 90]];
        for y in 0..12i32 {
            for x in 0..16i32 {
                let c = palette_in[((x + y) as usize) % palette_in.len()];
                let a = if (x + y) % 5 == 0 {
                    0
                } else if (x * 3 + y) % 7 == 0 {
                    180
                } else {
                    255
                };
                src.plot(x, y, [c[0], c[1], c[2], a]);
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: src.pixels(),
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };
        let entries = vec![
            ([20, 40, 60], [180, 30, 90]),
            ([100, 150, 200], [40, 220, 120]),
        ];
        for (simple, scale, alpha) in [
            (false, [1.0, 1.0], 1.0),
            (false, [2.0, 2.0], 0.8),
            (true, [2.0, 2.0], 1.0),
            (true, [-1.0, 1.0], 0.7),
        ] {
            let shader = PreparedShader::PaletteMapper {
                entries: entries.clone(),
                blend: 0.65,
                simple,
            };
            let mut fast = Canvas::new(40, 30).unwrap();
            let mut slow = Canvas::new(40, 30).unwrap();
            for y in 0..30i32 {
                for x in 0..40i32 {
                    let bg = [15, 25, 35, 255];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            let pos = if scale[0] < 0.0 { [20.0, 2.0] } else { [2.0, 2.0] };
            let mut style = default_sprite_draw(pos);
            style.scale = scale;
            style.alpha = alpha;
            style.blend = Color(0x00E0C0A0);
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &shader);
            let tint = style.blend.rgba(alpha);
            for y in 0..30usize {
                for x in 0..40usize {
                    let lx = (x as f64 + 0.5 - pos[0]) / scale[0];
                    let ly = (y as f64 + 0.5 - pos[1]) / scale[1];
                    if (0.0..16.0).contains(&lx) && (0.0..12.0).contains(&ly) {
                        let base = img.sample([lx, ly], page.source, false).unwrap();
                        if let Some(rgba) = shader.shade_pixel(ShadeInput {
                            base,
                            tint,
                            atlas_uv: [lx * (1.0 / 16.0), ly * (1.0 / 12.0)],
                            frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                            world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y * 40 + x) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
            }
            for y in 0..30i32 {
                for x in 0..40i32 {
                    assert_eq!(
                        fast.pixel(x, y),
                        slow.pixel(x, y),
                        "PaletteMapper mismatch simple={simple} scale={scale:?} at ({x},{y})"
                    );
                }
            }
        }

        // ForceColour with bm_add
        let fc = PreparedShader::ForceColour { rgb: [240, 120, 60] };
        let mut fast_fc = Canvas::new(24, 18).unwrap();
        let mut slow_fc = Canvas::new(24, 18).unwrap();
        for y in 0..18i32 {
            for x in 0..24i32 {
                let bg = [40, 50, 60, 200];
                fast_fc.plot(x, y, bg);
                slow_fc.plot(x, y, bg);
            }
        }
        fast_fc.raster.set_blend_mode(1);
        slow_fc.raster.set_blend_mode(1);
        let mut fc_style = default_sprite_draw([2.0, 2.0]);
        fc_style.alpha = 0.75;
        fast_fc.blit_shaded(img, &page, &fc_style, [0.0, 0.0], &fc);
        let fc_tint = fc_style.blend.rgba(fc_style.alpha);
        for y in 2..14usize {
            for x in 2..18usize {
                let base = img
                    .sample([(x - 2) as f64 + 0.5, (y - 2) as f64 + 0.5], page.source, false)
                    .unwrap();
                if let Some(rgba) = fc.shade_pixel(ShadeInput {
                    base,
                    tint: fc_tint,
                    atlas_uv: [0.0, 0.0],
                    frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                    world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                    normal: [0.0, 0.0, 1.0],
                    base_img: Some(img),
                    linear: false,
                }) {
                    let off = (y * 24 + x) * 4;
                    slow_fc.raster.write(&mut slow_fc.pixels[off..off + 4], rgba);
                }
            }
        }
        for y in 0..18i32 {
            for x in 0..24i32 {
                assert_eq!(
                    fast_fc.pixel(x, y),
                    slow_fc.pixel(x, y),
                    "ForceColour bm_add mismatch at ({x},{y})"
                );
            }
        }

        // rectangle_shaded with shd_ripple under normal blend and sepalpha [2, 1, 5, 6]
        let ripple = PreparedShader::Ripple {
            center: [16.0, 16.0],
            rad: [12.0, 24.0, 4.0, 1.0],
            banding: 0,
            fading: true,
        };
        for sep in [false, true] {
            let mut fast_r = Canvas::new(32, 32).unwrap();
            let mut slow_r = Canvas::new(32, 32).unwrap();
            if sep {
                fast_r.raster.factors = [2, 1, 5, 6];
                slow_r.raster.factors = [2, 1, 5, 6];
            }
            let col = Color(0x00FF40C0);
            fast_r.rectangle_shaded([2.0, 2.0], [30.0, 30.0], false, col, 1.0, &ripple);
            let tint = col.rgba(1.0);
            for y in 2..30usize {
                for x in 2..30usize {
                    if let Some(rgba) = ripple.shade_pixel(ShadeInput {
                        base: [255; 4],
                        tint,
                        atlas_uv: [0.0, 0.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: None,
                        linear: false,
                    }) {
                        let off = (y * 32 + x) * 4;
                        slow_r.raster.write(&mut slow_r.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..32i32 {
                for x in 0..32i32 {
                    let a = fast_r.pixel(x, y);
                    let b = slow_r.pixel(x, y);
                    if sep && a[3] == 0 && b[3] == 0 {
                        continue;
                    }
                    assert_eq!(a, b, "Ripple rect mismatch sep={sep} at ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn ch3_mask_gradient_crt_and_rainbow_fast_paths_match_reference() {
        // 1. Canvas::rectangle alpha-only mask write & dest-alpha masked draw
        for mode in 0..3 {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let da = match (x + y) % 4 {
                        0 => 0,
                        1 => 128,
                        2 => 200,
                        _ => 255,
                    };
                    let bg = [(x * 9) as u8, (y * 11) as u8, 80, da];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            let (col, alpha) = match mode {
                0 => {
                    fast.raster.blend = false;
                    fast.raster.color_mask = [false, false, false, true];
                    slow.raster = fast.raster;
                    (Color(0x00123456), 0.5)
                }
                1 => {
                    fast.raster.blend = true;
                    fast.raster.factors = [7, 8, 7, 8];
                    fast.raster.alpha_test = true;
                    fast.raster.alpha_ref = 1;
                    slow.raster = fast.raster;
                    (Color(0x00E04090), 0.75)
                }
                _ => {
                    fast.raster.blend = true;
                    fast.raster.factors = [7, 8, 7, 8];
                    fast.raster.alpha_test = true;
                    fast.raster.alpha_ref = 200;
                    slow.raster = fast.raster;
                    (Color(0x00E04090), 0.5) // alpha=128 <= 200: rejected by alpha_test
                }
            };
            fast.rectangle([3.0, 2.0], [21.0, 15.0], false, col, alpha);
            let rgba = col.rgba(alpha);
            for y in 2..15i32 {
                for x in 3..21i32 {
                    slow.plot(x, y, rgba);
                }
            }
            assert_eq!(fast.pixels(), slow.pixels(), "rectangle mode={mode} mismatch");
        }

        // 2. Canvas::rectangle_color vertical & horizontal gradients vs polygon reference
        for (cols, dest_alpha) in [
            (
                [
                    [20, 40, 200, 255],
                    [20, 40, 200, 255],
                    [220, 100, 30, 255],
                    [220, 100, 30, 255],
                ],
                false,
            ),
            (
                [
                    [20, 40, 200, 180],
                    [220, 100, 30, 180],
                    [220, 100, 30, 180],
                    [20, 40, 200, 180],
                ],
                false,
            ),
            (
                [
                    [100, 240, 120, 255],
                    [100, 240, 120, 255],
                    [30, 80, 190, 255],
                    [30, 80, 190, 255],
                ],
                true,
            ),
        ] {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let bg = [40, 60, 80, if (x + y) % 3 == 0 { 0 } else if (x + y) % 3 == 1 { 128 } else { 255 }];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            if dest_alpha {
                fast.raster.factors = [7, 8, 7, 8];
                slow.raster.factors = [7, 8, 7, 8];
            }
            fast.rectangle_color([2.0, 3.0], [20.0, 15.0], cols, false);
            slow.polygon([[2.0, 3.0], [20.0, 3.0], [20.0, 15.0], [2.0, 15.0]], cols, false);
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            a[c].abs_diff(b[c]) <= 1,
                            "rectangle_color mismatch dest_alpha={dest_alpha} at ({x},{y}): fast={a:?} slow={b:?}"
                        );
                    }
                }
            }
        }

        // 3. Canvas::blit alpha-mask write & dest-alpha blend (1:1 and scaled) vs reference
        let mut src = Canvas::new(16, 12).unwrap();
        for y in 0..12i32 {
            for x in 0..16i32 {
                let a = match (x + y) % 4 {
                    0 => 0,
                    1 => 1,
                    2 => 140,
                    _ => 255,
                };
                src.plot(x, y, [(x * 16) as u8, (y * 21) as u8, 170, a]);
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: src.pixels(),
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };
        for (alpha_mask, alpha_test, scale, tint_col, alpha) in [
            (true, false, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            (true, true, [2.0, 2.0], Color(0x00FFFFFF), 0.6),
            (false, true, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            (false, true, [-2.0, 1.0], Color(0x0080C0FF), 0.8),
            (false, false, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
        ] {
            let mut fast = Canvas::new(40, 32).unwrap();
            let mut slow = Canvas::new(40, 32).unwrap();
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let da = match (x * 3 + y) % 4 {
                        0 => 0,
                        1 => 90,
                        2 => 200,
                        _ => 255,
                    };
                    let bg = [50, 70, 90, da];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            if alpha_mask {
                fast.raster.blend = false;
                fast.raster.color_mask = [false, false, false, true];
            } else {
                fast.raster.blend = true;
                fast.raster.factors = [7, 8, 7, 8];
            }
            fast.raster.alpha_test = alpha_test;
            fast.raster.alpha_ref = 1;
            slow.raster = fast.raster;
            let mut style = default_sprite_draw([36.0, 4.0]);
            if scale[0] > 0.0 {
                style.position = [4.0, 4.0];
            }
            style.scale = scale;
            style.blend = tint_col;
            style.alpha = alpha;
            fast.blit(img, &page, &style, [0.0, 0.0]);
            // Reference via general path by forcing a tiny non-zero-like angle=360.0? No, use fog=Some(([0;4],0))!
            slow.raster.fog = Some(([0, 0, 0, 0], 0));
            slow.blit(img, &page, &style, [0.0, 0.0]);
            assert_eq!(
                fast.pixels(),
                slow.pixels(),
                "blit mask/dest_alpha mismatch am={alpha_mask} at={alpha_test} scale={scale:?}"
            );
        }

        // 4. PreparedShader::Crt1 fast path vs shade_pixel reference
        for (chroma, blend_enabled, tint_col, alpha) in [
            (0.0, true, Color(0x00FFFFFF), 1.0),
            (2.5, true, Color(0x00FFFFFF), 1.0),
            (1.5, false, Color(0x00E0C0A0), 0.75),
        ] {
            let shader = PreparedShader::Crt1 {
                texel: [1.0 / 16.0, 1.0 / 12.0],
                vig_scale: 0.25,
                vig_int: 15.0,
                chroma,
                filter_amt: 0.2,
                time: 1.35,
            };
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    fast.plot(x, y, [30, 40, 50, 255]);
                    slow.plot(x, y, [30, 40, 50, 255]);
                }
            }
            fast.raster.blend = blend_enabled;
            slow.raster.blend = blend_enabled;
            let mut style = default_sprite_draw([2.0, 2.0]);
            style.blend = tint_col;
            style.alpha = alpha;
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &shader);
            let tint = tint_col.rgba(alpha);
            for y in 2..14usize {
                for x in 2..18usize {
                    let sx = (x - 2) as f64 + 0.5;
                    let sy = (y - 2) as f64 + 0.5;
                    let base = img.sample([sx, sy], page.source, false).unwrap();
                    if let Some(rgba) = shader.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [sx / 16.0, sy / 12.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(img),
                        linear: false,
                    }) {
                        let off = (y * 24 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            a[c].abs_diff(b[c]) <= 1,
                            "Crt1 mismatch chroma={chroma} blend={blend_enabled} at ({x},{y}): fast={a:?} slow={b:?}"
                        );
                    }
                }
            }
        }

        // 5. PreparedShader::Rainbow fast path vs shade_pixel reference
        let rainbow = PreparedShader::Rainbow {
            u0: 0.0,
            inv_du: 1.0,
            offset: 0.37,
        };
        for blend_enabled in [false, true] {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    fast.plot(x, y, [25, 35, 45, 255]);
                    slow.plot(x, y, [25, 35, 45, 255]);
                }
            }
            fast.raster.blend = blend_enabled;
            slow.raster.blend = blend_enabled;
            let mut style = default_sprite_draw([2.0, 2.0]);
            style.blend = Color(0x00D0E0FF);
            style.alpha = 0.8;
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &rainbow);
            let tint = style.blend.rgba(style.alpha);
            for y in 2..14usize {
                for x in 2..18usize {
                    let sx = (x - 2) as f64 + 0.5;
                    let sy = (y - 2) as f64 + 0.5;
                    let base = img.sample([sx, sy], page.source, false).unwrap();
                    if let Some(rgba) = rainbow.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [sx / 16.0, sy / 12.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(img),
                        linear: false,
                    }) {
                        let off = (y * 24 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            assert_eq!(
                fast.pixels(),
                slow.pixels(),
                "Rainbow mismatch blend={blend_enabled}"
            );
        }

        // 6. PreparedShader::BoxBlur (horizontal & vertical) fast path vs shade_pixel reference
        let box_cases = [
            // shd_blur_h: odd symmetric radius, fractional offset (obj_ch5_DW30_Draw_0 pattern)
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: -5,
                    end: 5,
                },
                [2.37, 1.63],
                [1.0, 1.0],
                true,
                false,
                Color(0x00FFFFFF),
                0.75,
            ),
            // shd_blur_h: radius 0 (1 tap), alpha 0.15
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: 0,
                    end: 0,
                },
                [0.25, 2.75],
                [1.0, 1.0],
                true,
                false,
                Color(0x00FFFFFF),
                0.15,
            ),
            // shd_blur_left: asymmetric [0..=4], tinted, scaled + flipped, blend disabled
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: 0,
                    end: 4,
                },
                [36.0, 2.0],
                [-2.0, 1.5],
                false,
                false,
                Color(0x0080C0FF),
                0.6,
            ),
            // shd_blur_h with additive blending
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: -3,
                    end: 3,
                },
                [2.0, 2.0],
                [1.0, 1.0],
                true,
                true,
                Color(0x00E0A060),
                0.5,
            ),
            // shd_blur_cardinal vertical (1:1)
            (
                PreparedShader::BoxBlur {
                    step: [0.0, 1.0 / 12.0],
                    start: -3,
                    end: 3,
                },
                [2.4, 2.6],
                [1.0, 1.0],
                true,
                false,
                Color(0x00FFFFFF),
                0.8,
            ),
            // shd_blur_cardinal vertical (scaled & flipped vertically)
            (
                PreparedShader::BoxBlur {
                    step: [0.0, 1.0 / 12.0],
                    start: -2,
                    end: 2,
                },
                [2.0, 26.0],
                [1.0, -2.0],
                true,
                false,
                Color(0x00FFD090),
                0.9,
            ),
        ];
        for (idx, (blur, pos, scale, blend_enabled, add, tint_col, alpha)) in
            box_cases.into_iter().enumerate()
        {
            let mut fast = Canvas::new(40, 32).unwrap();
            let mut slow = Canvas::new(40, 32).unwrap();
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let bg = [((x * 7 + y * 3) & 255) as u8, 45, 75, 255];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            fast.raster.blend = blend_enabled;
            if add {
                fast.raster.factors = [5, 2, 5, 2];
            }
            slow.raster = fast.raster;
            let mut style = default_sprite_draw(pos);
            style.scale = scale;
            style.blend = tint_col;
            style.alpha = alpha;
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &blur);
            let tint = tint_col.rgba(alpha);
            for y in 0..32i32 {
                let ly = (f64::from(y) + 0.5 - pos[1]) / scale[1];
                if !(0.0..12.0).contains(&ly) {
                    continue;
                }
                for x in 0..40i32 {
                    let lx = (f64::from(x) + 0.5 - pos[0]) / scale[0];
                    if !(0.0..16.0).contains(&lx) {
                        continue;
                    }
                    if let Some(base) = img.sample([lx, ly], page.source, false) {
                        if let Some(rgba) = blur.shade_pixel(ShadeInput {
                            base,
                            tint,
                            atlas_uv: [lx * (1.0 / 16.0), ly * (1.0 / 12.0)],
                            frag_coord: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            world_pos: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y as usize * 40 + x as usize) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
            }
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    assert_eq!(
                        a, b,
                        "BoxBlur case #{idx} mismatch at ({x},{y})"
                    );
                }
            }
        }
    }

    #[test]
    fn knight_battle_fast_paths_parity() {
        let mut src_rgba = vec![0u8; 16 * 12 * 4];
        for y in 0..12usize {
            for x in 0..16usize {
                let off = (y * 16 + x) * 4;
                let inside = (3..=12).contains(&x) && (2..=9).contains(&y);
                src_rgba[off] = ((x * 17 + y * 9) & 0xff) as u8;
                src_rgba[off + 1] = ((x * 7 + y * 23) & 0xff) as u8;
                src_rgba[off + 2] = ((x * 13 + y * 11) & 0xff) as u8;
                src_rgba[off + 3] = if inside {
                    if (x + y) % 3 == 0 { 160 } else { 255 }
                } else {
                    0
                };
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: &src_rgba,
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };

        // 1. FountainEffect_fast parity (normal & alt, normal & add blend)
        for (idx, &(alt, blend_mode, tint_rgb, alpha)) in [
            (false, 0, Color(0x00ff_8844), 1.0),
            (true, 0, Color(0x00cc_66ff), 0.8),
            (true, 1, Color(0x00ff_ffff), 1.0),
        ]
        .iter()
        .enumerate()
        {
            let shader = PreparedShader::FountainEffect {
                time: 12.34,
                fall: 3.5,
                pos_offset: [0.25, 0.1],
                res: [2.0, 2.0],
                uvs: [0.0, 0.0, 1.0, 1.0],
                alt,
            };
            let style = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [4.0, 3.0],
                scale: [2.0, 2.0],
                angle: 0.0,
                blend: tint_rgb,
                alpha,
                gradient: None,
            };
            let mut fast = Canvas::new(40, 32).unwrap();
            let mut slow = Canvas::new(40, 32).unwrap();
            fast.clear(Color(0x0011_2233), 1.0);
            slow.clear(Color(0x0011_2233), 1.0);
            fast.raster.set_blend_mode(blend_mode);
            slow.raster.set_blend_mode(blend_mode);
            fast.blit_with_shader(img, &page, &style, [0.0, 0.0], Some(&shader));
            let tint = style.blend.rgba(style.alpha);
            for y in 0..32i32 {
                let ly = (f64::from(y) + 0.5 - style.position[1]) / style.scale[1];
                if !(0.0..12.0).contains(&ly) {
                    continue;
                }
                for x in 0..40i32 {
                    let lx = (f64::from(x) + 0.5 - style.position[0]) / style.scale[0];
                    if !(0.0..16.0).contains(&lx) {
                        continue;
                    }
                    if let Some(base) = img.sample([lx, ly], page.source, false) {
                        if let Some(rgba) = shader.shade_pixel(ShadeInput {
                            base,
                            tint,
                            atlas_uv: [lx / 16.0, ly / 12.0],
                            frag_coord: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            world_pos: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y as usize * 40 + x as usize) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
            }
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            a[c].abs_diff(b[c]) <= 1,
                            "FountainEffect case #{idx} mismatch at ({x},{y}) ch {c}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
        }

        // 2. Outline_fast parity
        let outline = PreparedShader::Outline {
            col: [255, 64, 96, 255],
            step: [1.0 / 16.0, 1.0 / 12.0],
        };
        let style_o = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [2.0, 2.0],
            scale: [2.0, 2.0],
            angle: 0.0,
            blend: Color(0x00ee_ddcc),
            alpha: 0.75,
            gradient: None,
        };
        let mut fast_o = Canvas::new(40, 32).unwrap();
        let mut slow_o = Canvas::new(40, 32).unwrap();
        fast_o.clear(Color(0x0008_1018), 1.0);
        slow_o.clear(Color(0x0008_1018), 1.0);
        fast_o.blit_with_shader(img, &page, &style_o, [0.0, 0.0], Some(&outline));
        let tint_o = style_o.blend.rgba(style_o.alpha);
        for y in 0..32i32 {
            let ly = (f64::from(y) + 0.5 - style_o.position[1]) / style_o.scale[1];
            if !(0.0..12.0).contains(&ly) {
                continue;
            }
            for x in 0..40i32 {
                let lx = (f64::from(x) + 0.5 - style_o.position[0]) / style_o.scale[0];
                if !(0.0..16.0).contains(&lx) {
                    continue;
                }
                if let Some(base) = img.sample([lx, ly], page.source, false) {
                    if let Some(rgba) = outline.shade_pixel(ShadeInput {
                        base,
                        tint: tint_o,
                        atlas_uv: [lx / 16.0, ly / 12.0],
                        frag_coord: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                        world_pos: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(img),
                        linear: false,
                    }) {
                        let off = (y as usize * 40 + x as usize) * 4;
                        slow_o.raster.write(&mut slow_o.pixels[off..off + 4], rgba);
                    }
                }
            }
        }
        for y in 0..32i32 {
            for x in 0..40i32 {
                assert_eq!(
                    fast_o.pixel(x, y),
                    slow_o.pixel(x, y),
                    "Outline mismatch at ({x},{y})"
                );
            }
        }

        // 3. Rotated blit parity against general path (via alpha_test=false vs alpha_test=true, ref=0)
        let rot_style = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [20.0, 16.0],
            scale: [1.5, 1.5],
            angle: 37.0,
            blend: Color(0x00ff_cc88),
            alpha: 0.85,
            gradient: None,
        };
        let mut rot_fast = Canvas::new(40, 32).unwrap();
        let mut rot_ref = Canvas::new(40, 32).unwrap();
        rot_fast.clear(Color(0x0010_2030), 1.0);
        rot_ref.clear(Color(0x0010_2030), 1.0);
        rot_ref.raster.alpha_test = true;
        rot_ref.raster.alpha_ref = 0;
        rot_fast.blit(img, &page, &rot_style, [8.0, 6.0]);
        rot_ref.blit(img, &page, &rot_style, [8.0, 6.0]);
        for y in 0..32i32 {
            for x in 0..40i32 {
                assert_eq!(
                    rot_fast.pixel(x, y),
                    rot_ref.pixel(x, y),
                    "Rotated blit mismatch at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn circle_replace_blend_alpha_zero_punches_transparent_hole() {
        // Simulates DELTARUNE Ch4 obj_church_old_man_ripple_effect_Draw_0:
        // gpu_set_blendmode_ext(bm_one, bm_zero) draws concentric rings and then
        // punches out the center with draw_set_alpha(0); draw_circle(...).
        let mut canvas = Canvas::new(32, 32).unwrap();
        canvas.clear(Color(0), 0.0);
        canvas.raster.blend = true;
        canvas.raster.factors = [2, 1, 2, 1]; // bm_one, bm_zero
        canvas.raster.equations = [1, 1];

        canvas.circle([16.0, 16.0], 12.0, false, Color(0x00FF00), 1.0);
        canvas.circle([16.0, 16.0], 6.0, false, Color(0), 0.0);

        // Center must be punched out to fully transparent black.
        assert_eq!(&canvas.pixels[(16 * 32 + 16) * 4..][..4], &[0, 0, 0, 0]);
        // Outer ring must remain solid green.
        assert_eq!(&canvas.pixels[(7 * 32 + 16) * 4..][..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn replace_blend_preserves_shadows_under_transparent_draws() {
        // Simulates DELTARUNE Ch2 obj_teacup_Draw_0:
        // gpu_set_blendmode_ext(bm_one, bm_zero) drawing overlapping bullet shadows.
        let mut pixels = vec![0u8; 8 * 8 * 4];
        // Solid 4x4 square in the middle, transparent 2px border around it.
        for y in 2..6 {
            for x in 2..6 {
                let i = (y * 8 + x) * 4;
                pixels[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let img = ImageView {
            width: 8,
            height: 8,
            rgba: &pixels,
        };
        let page = PageItem {
            source: [0.0, 0.0, 8.0, 8.0],
            target: [0.0, 0.0, 8.0, 8.0],
            texture: 0,
        };
        let mut canvas = Canvas::new(16, 16).unwrap();
        canvas.clear(Color(0), 0.0);
        canvas.raster.blend = true;
        canvas.raster.factors = [2, 1, 2, 1]; // bm_one, bm_zero
        canvas.raster.equations = [1, 1];

        // 1. Draw visible bullet shadow at alpha = 0.8 (covering 4..12, 4..12).
        let shadow1 = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [0.0, 0.0],
            scale: [2.0, 2.0],
            angle: 0.0,
            blend: Color(0),
            alpha: 0.8,
            gradient: None,
        };
        canvas.blit(img, &page, &shadow1, [0.0, 0.0]);
        assert_eq!(canvas.pixel(8, 8), [0, 0, 0, 204]);

        // 2. Draw off-screen higher bullet at alpha = 0.0 over the center.
        // Must NOT punch a transparent hole into shadow1.
        let shadow_zero = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [4.0, 4.0],
            scale: [1.0, 1.0],
            angle: 0.0,
            blend: Color(0),
            alpha: 0.0,
            gradient: None,
        };
        canvas.blit(img, &page, &shadow_zero, [0.0, 0.0]);
        assert_eq!(canvas.pixel(8, 8), [0, 0, 0, 204]);

        // 3. Draw another visible bullet whose transparent corner overlaps (5, 5).
        // Must NOT erase (5, 5) with transparent corner pixels.
        let shadow2 = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [4.0, 4.0],
            scale: [1.0, 1.0],
            angle: 0.0,
            blend: Color(0),
            alpha: 0.6,
            gradient: None,
        };
        canvas.blit(img, &page, &shadow2, [0.0, 0.0]);
        assert_eq!(canvas.pixel(5, 5), [0, 0, 0, 204]);
        assert_eq!(canvas.pixel(8, 8), [0, 0, 0, 153]);
    }

    #[test]
    fn circle_color_multiply_fast_matches_general() {
        for &(c0, c1, alpha, mask) in &[
            (Color(0x00FFFFFF), Color(0x00000000), 1.0_f64, [true; 4]),
            (Color(0x00FF8040), Color(0x00204080), 0.75_f64, [true; 4]),
            (Color(0x00C0C0C0), Color(0x00101010), 0.5_f64, [true, true, true, false]),
        ] {
            let mut fast = Canvas::new(40, 40).unwrap();
            let mut slow = Canvas::new(40, 40).unwrap();
            for y in 0..40 {
                for x in 0..40 {
                    let px = [
                        ((x * 7) % 256) as u8,
                        ((y * 9) % 256) as u8,
                        (((x + y) * 5) % 256) as u8,
                        200,
                    ];
                    fast.plot(x, y, px);
                    slow.plot(x, y, px);
                }
            }
            fast.raster.blend = true;
            fast.raster.factors = [1, 3, 1, 3];
            fast.raster.equations = [1, 1];
            fast.raster.color_mask = mask;

            slow.raster = fast.raster;
            // Force generic fallback via alpha_test (alpha_ref=0; all circle pixels have a > 0)
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0;

            let cols = [c0.rgba(alpha), c1.rgba(alpha)];
            fast.circle_color([20.0, 20.0], 14.0, false, cols);
            slow.circle_color([20.0, 20.0], 14.0, false, cols);
            assert_eq!(fast.pixels(), slow.pixels(), "circle_color multiply mismatch for mask={mask:?}");
        }
    }

    #[test]
    fn blit_sepalpha_cone_and_subtract_alphatest_match_general() {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        for y in 0..8 {
            for x in 0..8 {
                let i = (y * 8 + x) * 4;
                rgba[i] = ((x * 35) % 256) as u8;
                rgba[i + 1] = ((y * 35) % 256) as u8;
                rgba[i + 2] = 180;
                rgba[i + 3] = if (x + y) % 3 == 0 { 0 } else if (x + y) % 3 == 1 { 120 } else { 255 };
            }
        }
        let img = ImageView {
            width: 8,
            height: 8,
            rgba: &rgba,
        };
        let page = PageItem {
            source: [0.0, 0.0, 8.0, 8.0],
            target: [0.0, 0.0, 8.0, 8.0],
            texture: 0,
        };
        let cases: &[([u8; 4], [bool; 4], bool, u8, [f64; 2], Color, f64)] = &[
            ([5, 2, 7, 1], [true; 4], true, 0, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            ([5, 6, 7, 1], [true; 4], true, 0, [2.0, 2.0], Color(0x00A0C0FF), 0.8),
            ([1, 4, 1, 4], [true; 4], true, 0, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            ([1, 4, 1, 4], [true; 4], true, 100, [2.0, 2.0], Color(0x00FFE080), 0.9),
            ([1, 4, 1, 4], [false, false, false, true], true, 50, [1.0, 1.0], Color(0x00FFFFFF), 0.75),
        ];
        for &(factors, mask, alpha_test, alpha_ref, scale, blend, alpha) in cases {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for y in 0..24 {
                for x in 0..24 {
                    let px = [
                        ((x * 11) % 256) as u8,
                        ((y * 13) % 256) as u8,
                        190,
                        180,
                    ];
                    fast.plot(x, y, px);
                    slow.plot(x, y, px);
                }
            }
            fast.raster.blend = true;
            fast.raster.factors = factors;
            fast.raster.equations = [1, 1];
            fast.raster.color_mask = mask;
            fast.raster.alpha_test = alpha_test;
            fast.raster.alpha_ref = alpha_ref;

            slow.raster = fast.raster;
            let draw_fast = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [4.0, 4.0],
                scale,
                angle: 0.0,
                blend,
                alpha,
                gradient: None,
            };
            let draw_slow = SpriteDraw {
                gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }),
                ..draw_fast
            };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            assert_eq!(
                fast.pixels(),
                slow.pixels(),
                "blit fast vs general mismatch for factors={factors:?} mask={mask:?} at={alpha_test} ref={alpha_ref}"
            );
        }
    }

    #[test]
    fn ch3_subtract_circle_rect_and_grad_triangle_match_general() {
        // 1. circle_color with bm_subtract (uniform & radial gradient)
        for colors in [
            [[255, 255, 255, 255], [255, 255, 255, 255]],
            [[200, 120, 60, 180], [20, 40, 220, 40]],
        ] {
            let mut fast = Canvas::new(32, 32).unwrap();
            let mut slow = Canvas::new(32, 32).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 19) % 256) as u8, ((i * 41) % 256) as u8, ((i * 73) % 256) as u8, 220]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [1, 4, 1, 4];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0; // force general path when colors[0][3] > 0
            fast.circle_color([16.0, 16.0], 11.0, false, colors);
            slow.circle_color([16.0, 16.0], 11.0, false, colors);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "circle bm_subtract mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 2. rectangle_color with bm_subtract (horizontal & vertical gradient)
        for cols in [
            [[255, 255, 255, 255], [0, 0, 0, 255], [0, 0, 0, 255], [255, 255, 255, 255]],
            [[200, 100, 50, 255], [200, 100, 50, 255], [20, 40, 180, 100], [20, 40, 180, 100]],
        ] {
            let mut fast = Canvas::new(32, 32).unwrap();
            let mut slow = Canvas::new(32, 32).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 13) % 256) as u8, ((i * 29) % 256) as u8, ((i * 59) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [1, 4, 1, 4];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            fast.rectangle_color([2.0, 3.0], [28.0, 27.0], cols, false);
            slow.polygon([[2.0, 3.0], [28.0, 3.0], [28.0, 27.0], [2.0, 27.0]], cols, false);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "rect bm_subtract mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 3. gradient triangle fast scanline path vs general raster.write
        let tri_verts = [[3.0, 4.0], [29.0, 8.0], [12.0, 28.0]];
        let tri_cols = [[255, 40, 80, 220], [40, 220, 100, 140], [30, 80, 255, 60]];
        for (blend, factors) in [(false, [5, 6, 5, 6]), (true, [5, 6, 5, 6]), (true, [5, 2, 5, 2])] {
            let mut fast = Canvas::new(32, 32).unwrap();
            let mut slow = Canvas::new(32, 32).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 11) % 256) as u8, ((i * 23) % 256) as u8, ((i * 37) % 256) as u8, 200]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = blend;
            fast.raster.factors = factors;
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0; // force general triangle path
            fast.polygon(tri_verts, tri_cols, false);
            slow.polygon(tri_verts, tri_cols, false);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "grad triangle mismatch (blend={blend}, factors={factors:?}) at {i}: fast={a} slow={b}");
            }
        }
    }

    #[test]
    fn ch3_sepalpha_over_rotated_dest_alpha_and_lum_to_trans_match_general() {
        let mut src_px = vec![0u8; 8 * 8 * 4];
        for y in 0..8 {
            for x in 0..8 {
                let off = (y * 8 + x) * 4;
                src_px[off] = (x * 36) as u8;
                src_px[off + 1] = (y * 36) as u8;
                src_px[off + 2] = ((x + y) * 18) as u8;
                src_px[off + 3] = if (x + y) % 5 == 0 { 0 } else { (60 + x * 25).min(255) as u8 };
            }
        }
        let img = ImageView { width: 8, height: 8, rgba: &src_px };
        let page = PageItem {
            source: [0.0, 0.0, 8.0, 8.0],
            target: [0.0, 0.0, 8.0, 8.0],
            texture: 0,
        };
        let blend = Color(0xFFB4DC);

        // 1. sepalpha_over [5, 6, 2, 6] (chromakey_on)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 17) % 256) as u8, ((i * 31) % 256) as u8, ((i * 53) % 256) as u8, ((i * 29) % 256) as u8]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 2, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend, alpha: 0.85, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            assert_eq!(fast.pixels(), slow.pixels(), "sepalpha_over [5,6,2,6] mismatch");
        }

        // 2. rotated dest_alpha_blend + alpha_test (obj_dw_green_room_bg_fx)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 19) % 256) as u8, ((i * 37) % 256) as u8, ((i * 61) % 256) as u8, if i % 3 == 0 { 0 } else if i % 3 == 1 { 128 } else { 255 }]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [7, 8, 7, 8];
            fast.raster.equations = [1, 1];
            fast.raster.alpha_test = true;
            fast.raster.alpha_ref = 10;
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [12.0, 12.0], scale: [2.0, 2.0], angle: 27.0, blend, alpha: 0.9, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            fast.blit(img, &page, &draw_fast, [4.0, 4.0]);
            slow.blit(img, &page, &draw_slow, [4.0, 4.0]);
            assert_eq!(fast.pixels(), slow.pixels(), "rotated dest_alpha + alpha_test mismatch");
        }

        // 3. PreparedShader::LuminosityToTransparency fast path vs general shader path
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 23) % 256) as u8, ((i * 43) % 256) as u8, ((i * 67) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 5, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend: Color::WHITE, alpha: 0.75, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [Color::WHITE; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            let shader = PreparedShader::LuminosityToTransparency;
            fast.blit_shaded(img, &page, &draw_fast, [0.0, 0.0], &shader);
            slow.blit_shaded(img, &page, &draw_slow, [0.0, 0.0], &shader);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "LuminosityToTransparency mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 4. PreparedShader::FakeDepth fast path vs general shader path (Ch4 Titan climb)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 11) % 256) as u8, ((i * 29) % 256) as u8, ((i * 47) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 5, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend, alpha: 0.85, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            let shader = PreparedShader::FakeDepth { extents: [0.45, 0.45], center_x: 0.5 };
            fast.blit_shaded(img, &page, &draw_fast, [0.0, 0.0], &shader);
            slow.blit_shaded(img, &page, &draw_slow, [0.0, 0.0], &shader);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "FakeDepth fast mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 5. PreparedShader::Prophecy fast path vs general shader path (Ch4 3rd Sanctuary)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 13) % 256) as u8, ((i * 31) % 256) as u8, ((i * 53) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 5, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend: Color::WHITE, alpha: 0.8, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [Color::WHITE; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            let mut s1_px = vec![0u8; 8 * 8 * 4];
            let mut s2_px = vec![0u8; 8 * 8 * 4];
            for (i, px) in s1_px.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 17) % 256) as u8, ((i * 41) % 256) as u8, ((i * 73) % 256) as u8, 255]);
            }
            for (i, px) in s2_px.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 29) % 256) as u8, ((i * 59) % 256) as u8, ((i * 89) % 256) as u8, 255]);
            }
            let shader = PreparedShader::Prophecy {
                s1: Some(crate::shaders::ShaderImage::Owned { width: 8, height: 8, rgba: s1_px }),
                s2: Some(crate::shaders::ShaderImage::Owned { width: 8, height: 8, rgba: s2_px }),
                time: 12.5,
                opacity: 0.75,
                col: [0.3, 0.7, 1.0],
            };
            fast.blit_shaded(img, &page, &draw_fast, [0.0, 0.0], &shader);
            slow.blit_shaded(img, &page, &draw_slow, [0.0, 0.0], &shader);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "Prophecy fast mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 6. alpha_blend_mask_fast (color_mask=[false,false,false,true] with normal & add blend)
        for &factors in &[[5, 6, 5, 6], [5, 2, 5, 2]] {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[100, 150, 200, ((i * 37) % 256) as u8]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = factors;
            fast.raster.equations = [1, 1];
            fast.raster.color_mask = [false, false, false, true];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend, alpha: 0.65, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            assert_eq!(fast.pixels(), slow.pixels(), "alpha_blend_mask mismatch for factors={factors:?}");
        }
    }

    #[test]
    fn pal_swapper_dest_alpha_with_zero_tint_alpha_and_alpha_test() {
        // Reproduces DELTARUNE Ch3 Board 4 (obj_ch3_GSC07_bg):
        // gpu_set_blendmode_ext(bm_dest_alpha=7, bm_inv_dest_alpha=8),
        // gpu_set_alphatestenable(true), pal_swap_set(...), draw_sprite_ext(..., alpha=0).
        // shd_pal_swapper calls DoAlphaTest(col) on texture alpha BEFORE multiplying by v_vColour.
        let mut dst = Canvas::new(4, 1).unwrap();
        dst.raster.blend = false;
        // Pixel 0: dest.a = 255 (stage floor mask), pixel 1: dest.a = 0 (TV cutout),
        // pixel 2: dest.a = 255 (source transparent), pixel 3: dest.a = 255 (unmapped source).
        dst.plot(0, 0, [5, 5, 5, 255]);
        dst.plot(1, 0, [200, 100, 20, 0]);
        dst.plot(2, 0, [30, 40, 50, 255]);
        dst.plot(3, 0, [5, 5, 5, 255]);

        let mut src = Canvas::new(4, 1).unwrap();
        src.raster.blend = false;
        src.plot(0, 0, [10, 20, 30, 255]); // mapped by palette -> [180, 40, 60, 255]
        src.plot(1, 0, [10, 20, 30, 255]); // masked out by dest.a == 0
        src.plot(2, 0, [10, 20, 30, 0]);   // discarded by DoAlphaTest(col)
        src.plot(3, 0, [70, 80, 90, 255]); // unmapped -> stays [70, 80, 90, 255]

        dst.raster.blend = true;
        dst.raster.factors = [7, 8, 7, 8]; // bm_dest_alpha, bm_inv_dest_alpha
        dst.raster.equations = [1, 1];
        dst.raster.alpha_test = true;
        dst.raster.alpha_ref = 0;

        let shader = PreparedShader::PalSwapper {
            entries: vec![([10, 20, 30, 255], [180, 40, 60, 255])],
        };
        let page = PageItem {
            source: [0.0, 0.0, 4.0, 1.0],
            target: [0.0, 0.0, 4.0, 1.0],
            texture: 0,
        };
        let style = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [0.0, 0.0],
            scale: [1.0, 1.0],
            angle: 0.0,
            blend: Color(0x00FF_FFFF),
            alpha: 0.0,
            gradient: None,
        };
        let view = ImageView {
            width: src.width as usize,
            height: src.height as usize,
            rgba: src.pixels(),
        };
        dst.blit_shaded(view, &page, &style, [0.0, 0.0], &shader);

        // Pixel 0: palette-swapped RGB written (dest.a was 255), out.a = 0*1 + 1*0 = 0
        assert_eq!(dst.pixel(0, 0), [180, 40, 60, 0]);
        // Pixel 1: TV cutout (dest.a == 0) preserves lava background
        assert_eq!(dst.pixel(1, 0), [200, 100, 20, 0]);
        // Pixel 2: transparent source pixel discarded by DoAlphaTest(col)
        assert_eq!(dst.pixel(2, 0), [30, 40, 50, 255]);
        // Pixel 3: unmapped opaque source pixel written
        assert_eq!(dst.pixel(3, 0), [70, 80, 90, 0]);
    }

    #[test]
    fn roar_parallel_blit_and_circle_match_reference() {
        // Exercises parallel_for paths (area_px >= 65_536, ys_len >= 48) used by
        // DELTARUNE Ch3 Roaring Knight afterimage_screen, ball_surface add_blend,
        // and multiply-gradient circles.
        let (w, h) = (320u32, 240u32);
        let mut src_canvas = Canvas::new(w, h).unwrap();
        for (i, px) in src_canvas.pixels.chunks_exact_mut(4).enumerate() {
            let r = if i % 5 == 0 { 0 } else { ((i * 19) % 256) as u8 };
            let g = if i % 5 == 0 { 0 } else { ((i * 37) % 256) as u8 };
            let b = if i % 5 == 0 { 0 } else { ((i * 53) % 256) as u8 };
            let a = match i % 7 {
                0 => 0,
                1 => 128,
                _ => 255,
            };
            px.copy_from_slice(&[r, g, b, a]);
        }
        let img = ImageView { width: w as usize, height: h as usize, rgba: &src_canvas.pixels };
        let page = PageItem {
            source: [0.0, 0.0, w as f64, h as f64],
            target: [0.0, 0.0, w as f64, h as f64],
            texture: 0,
        };

        let make_bg = || {
            let mut c = Canvas::new(w, h).unwrap();
            for (i, px) in c.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[
                    ((i * 13) % 256) as u8,
                    ((i * 29) % 256) as u8,
                    ((i * 43) % 256) as u8,
                    255,
                ]);
            }
            c
        };

        // 1. Near-1x upscaled rgb_white alpha-blended blit (obj_afterimage_screen)
        {
            let mut fast = make_bg();
            let mut slow = make_bg();
            let draw_fast = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [-8.0, -6.0],
                scale: [1.28, 1.28], // 65536 / 1.28 = 51200 exact in 16.16 fixed-point
                angle: 0.0,
                blend: Color::WHITE,
                alpha: 0.45,
                gradient: None,
            };
            let draw_slow = SpriteDraw {
                gradient: Some(Gradient {
                    colors: [Color::WHITE; 4],
                    rect: [0.0, 0.0, w as f64, h as f64],
                }),
                ..draw_fast
            };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    let fp = &fast.pixels()[i..i + 4];
                    let sp = &slow.pixels()[i..i + 4];
                    assert_eq!(fp, sp, "near-1x upscaled parallel blit mismatch at ({x}, {y})");
                }
            }
        }

        // 2. 1:1 add_blend (opaque white + tinted with black pixels, obj_knight_roaring2)
        for &(blend, alpha) in &[
            (Color::WHITE, 1.0),
            (Color(0x40_80_FF), 0.65),
        ] {
            let mut fast = make_bg();
            let mut slow = make_bg();
            fast.raster.factors = [5, 2, 5, 2];
            slow.raster.factors = [5, 2, 5, 2];
            let draw_fast = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                angle: 0.0,
                blend,
                alpha,
                gradient: None,
            };
            let draw_slow = SpriteDraw {
                gradient: Some(Gradient {
                    colors: [blend; 4],
                    rect: [0.0, 0.0, w as f64, h as f64],
                }),
                ..draw_fast
            };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    let fp = &fast.pixels()[i..i + 4];
                    let sp = &slow.pixels()[i..i + 4];
                    assert_eq!(fp, sp, "1:1 add_blend parallel blit mismatch for alpha={alpha} at ({x}, {y})");
                }
            }
        }

        // 3. Parallelized multiply-gradient circle_color (obj_knight_roaring2 ball_surface)
        {
            let mut fast = make_bg();
            let mut slow = make_bg();
            fast.raster.factors = [1, 3, 1, 3];
            slow.raster.factors = [1, 3, 1, 3];
            // Trigger fallback scalar path on `slow` via alpha_test=true (ref=0, all a=255 pass)
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0;
            let c0 = Color::WHITE.rgba(1.0);
            let c1 = Color(5855577).rgba(1.0);
            fast.circle_color([160.0, 120.0], 400.0, false, [c0, c1]);
            slow.circle_color([160.0, 120.0], 400.0, false, [c0, c1]);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!(
                    (i16::from(a) - i16::from(b)).abs() <= 1,
                    "parallel circle_color mismatch at {i}: fast={a} slow={b}"
                );
            }
        }
    }
