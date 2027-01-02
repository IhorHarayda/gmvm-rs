use super::*;
use crate::graphics::Graphics;
use crate::graphics::{Canvas, SpriteDraw};
use crate::render_state::RenderState;
use crate::render_state::default_sprite_draw;
use std::sync::Arc;

#[test]
fn shadowblend_forcefullalpha_forcecolour_and_palswapper() {
    let si = |base: [u8; 4]| ShadeInput {
        base,
        tint: [255; 4],
        atlas_uv: [0.0, 0.0],
        frag_coord: [0.0; 2],
        world_pos: [0.0; 2],
        normal: [0.0, 0.0, 1.0],
        base_img: None,
        linear: false,
    };
    let shadow = PreparedShader::ShadowBlend {
        col: [80, 40, 120, 200],
    };
    assert_eq!(
        shadow.shade_pixel(si([10, 20, 30, 0])),
        Some([80, 40, 120, 0])
    );
    assert_eq!(
        shadow.shade_pixel(si([10, 20, 30, 128])),
        Some([80, 40, 120, 128])
    );
    assert_eq!(
        shadow.shade_pixel(si([10, 20, 30, 255])),
        Some([80, 40, 120, 200])
    );

    let full_a = PreparedShader::ForceFullAlpha;
    assert_eq!(
        full_a.shade_pixel(si([50, 60, 70, 0])),
        Some([50, 60, 70, 0])
    );
    assert_eq!(
        full_a.shade_pixel(si([50, 60, 70, 12])),
        Some([50, 60, 70, 255])
    );

    let force_col = PreparedShader::ForceColour {
        rgb: [200, 100, 50],
    };
    assert_eq!(
        force_col.shade_pixel(si([10, 20, 30, 255])),
        Some([200, 100, 50, 255])
    );

    let pal = PreparedShader::PalSwapper {
        entries: vec![([10, 20, 30, 255], [200, 210, 220, 255])],
    };
    assert_eq!(
        pal.shade_pixel(si([10, 20, 30, 255])),
        Some([200, 210, 220, 255])
    );
    assert_eq!(
        pal.shade_pixel(si([50, 20, 30, 255])),
        Some([50, 20, 30, 255])
    );
}

#[test]
fn lut_512_fast_path_blits_identity_and_tinted_luts() {
    // Build a 512x512 8x8-slice LUT where red is halved, green/blue preserved.
    let mut lut_rgba = vec![0u8; 512 * 512 * 4];
    for b_slice in 0..64usize {
        let bx = (b_slice % 8) * 64;
        let by = (b_slice / 8) * 64;
        let b_val = ((b_slice * 255 + 31) / 63) as u8;
        for g_i in 0..64usize {
            let g_val = ((g_i * 255 + 31) / 63) as u8;
            for r_i in 0..64usize {
                let r_val = ((r_i * 255 + 31) / 63) as u8;
                let idx = ((by + g_i) * 512 + (bx + r_i)) * 4;
                lut_rgba[idx] = r_val / 2;
                lut_rgba[idx + 1] = g_val;
                lut_rgba[idx + 2] = b_val;
                lut_rgba[idx + 3] = 255;
            }
        }
    }
    let lut_view = ImageView {
        width: 512,
        height: 512,
        rgba: &lut_rgba,
    };
    let shader = PreparedShader::Lut {
        strength: 1.0,
        tex: ShaderImage::Borrowed(lut_view),
        region: [0.0, 0.0, 512.0, 512.0],
    };
    let mut src = Canvas::new(2, 1).unwrap();
    src.pixels_mut()[0..8].copy_from_slice(&[200, 120, 60, 255, 100, 50, 240, 255]);

    let mut dst = Canvas::new(2, 1).unwrap();
    let draw: SpriteDraw = default_sprite_draw([0.0, 0.0]);
    dst.draw_canvas_shaded(&src, &draw, Some(&shader));

    let p0 = dst.pixel(0, 0);
    assert!((i32::from(p0[0]) - 100).abs() <= 2, "p0={p0:?}");
    assert!((i32::from(p0[1]) - 120).abs() <= 2, "p0={p0:?}");
    assert!((i32::from(p0[2]) - 60).abs() <= 2, "p0={p0:?}");
    assert_eq!(p0[3], 255);

    let p1 = dst.pixel(1, 0);
    assert!((i32::from(p1[0]) - 50).abs() <= 2, "p1={p1:?}");
    assert!((i32::from(p1[1]) - 50).abs() <= 2, "p1={p1:?}");
    assert!((i32::from(p1[2]) - 240).abs() <= 2, "p1={p1:?}");
    assert_eq!(p1[3], 255);
}

#[test]
fn ported_ch2_to_ch5_shaders_render_expected_pixels() {
    // 1. shd_outline paints transparent pixels adjacent to opaque ones
    let mut src = Canvas::new(3, 3).unwrap();
    src.plot(1, 1, [200, 100, 50, 255]);
    let outline = PreparedShader::Outline {
        col: [255, 255, 0, 255],
        step: [1.0 / 3.0, 1.0 / 3.0],
    };
    let mut dst = Canvas::new(3, 3).unwrap();
    dst.draw_canvas_shaded(&src, &default_sprite_draw([0.0, 0.0]), Some(&outline));
    assert_eq!(dst.pixel(1, 1), [200, 100, 50, 255]);
    assert_eq!(dst.pixel(0, 1), [255, 255, 0, 255]);
    assert_eq!(dst.pixel(2, 2), [255, 255, 0, 255]);

    // 2. shd_blur_h averages horizontal neighbors
    let mut line = Canvas::new(3, 1).unwrap();
    line.plot(0, 0, [0, 0, 0, 255]);
    line.plot(1, 0, [255, 0, 0, 255]);
    line.plot(2, 0, [0, 0, 0, 255]);
    let blur = PreparedShader::BoxBlur {
        step: [1.0 / 3.0, 0.0],
        start: -1,
        end: 1,
    };
    let mut blurred = Canvas::new(3, 1).unwrap();
    blurred.draw_canvas_shaded(&line, &default_sprite_draw([0.0, 0.0]), Some(&blur));
    assert!((i32::from(blurred.pixel(1, 0)[0]) - 85).abs() <= 2);

    // 3. _filter_tintfilter_shader, shd_alpha_floor, shd_rgb_replace, shd_petalcut, shd_ripple
    let si = |base: [u8; 4], frag: [f64; 2]| ShadeInput {
        base,
        tint: [255; 4],
        atlas_uv: [0.5, 0.5],
        frag_coord: frag,
        world_pos: frag,
        normal: [0.25, 0.5, 0.5],
        base_img: None,
        linear: false,
    };
    let tint_sh = PreparedShader::TintFilter {
        col: [0.5, 1.0, 0.0, 1.0],
    };
    assert_eq!(
        tint_sh.shade_pixel(si([200, 100, 255, 255], [0.0, 0.0])),
        Some([100, 100, 0, 255])
    );
    assert_eq!(
        PreparedShader::AlphaFloor.shade_pixel(si([10, 20, 30, 200], [0.0, 0.0])),
        Some([10, 20, 30, 0])
    );
    assert_eq!(
        PreparedShader::AlphaFloor.shade_pixel(si([10, 20, 30, 255], [0.0, 0.0])),
        Some([10, 20, 30, 255])
    );
    let rep = PreparedShader::RgbReplace {
        r: [0.0, 1.0, 0.0],
        g: [0.0, 0.0, 1.0],
        b: [1.0, 0.0, 0.0],
    };
    assert_eq!(
        rep.shade_pixel(si([255, 0, 0, 255], [0.0, 0.0])),
        Some([0, 255, 0, 255])
    );
    let cut = PreparedShader::PetalCut {
        bottom: [10.0, 0.0],
        top: [10.0, 20.0],
    };
    assert_eq!(
        cut.shade_pixel(si([255, 255, 255, 255], [5.0, 10.0])),
        Some([0, 0, 0, 0])
    );
    assert_eq!(
        cut.shade_pixel(si([255, 255, 255, 255], [15.0, 10.0])),
        Some([255, 255, 255, 255])
    );

    // 4. sh_perspective uses normal.xy / normal.z as UV coordinates
    let mut tex = Canvas::new(2, 1).unwrap();
    tex.plot(0, 0, [255, 0, 0, 255]);
    tex.plot(1, 0, [0, 0, 255, 255]);
    let persp_px = PreparedShader::Perspective.shade_pixel(ShadeInput {
        base: [0; 4],
        tint: [255; 4],
        atlas_uv: [0.0, 0.0],
        frag_coord: [0.0, 0.0],
        world_pos: [0.0, 0.0],
        normal: [1.5, 1.0, 2.0], // u = 0.75 (blue half), v = 0.5
        base_img: Some(ImageView {
            width: 2,
            height: 1,
            rgba: tex.pixels(),
        }),
        linear: false,
    });
    assert_eq!(persp_px, Some([0, 0, 255, 255]));
}

#[test]
fn shd_ripple_fades_by_default_without_fading_uniform() {
    let graphics = Graphics::default();
    let shader_names = vec![Arc::from("shd_ripple")];
    let mut render = RenderState::default();
    render.current_shader = 0;
    let u_center = render.get_or_create_uniform(0, "rippleCenter");
    let u_rad = render.get_or_create_uniform(0, "rippleRad");
    render.set_uniform_f(u_center, vec![50.0, 50.0]);
    // rad_cur == rad_max -> fully faded out when fading is enabled by default
    render.set_uniform_f(u_rad, vec![100.0, 100.0, 15.0]);
    let prepared =
        prepare_shader(&graphics, &shader_names, &render, None).expect("shd_ripple should prepare");
    match prepared {
        PreparedShader::Ripple { fading, .. } => {
            assert!(fading, "shd_ripple must default to fading=true");
        }
        _ => panic!("expected PreparedShader::Ripple"),
    }
    let px = prepared.shade_pixel(ShadeInput {
        base: [255; 4],
        tint: [255, 255, 0, 255],
        atlas_uv: [0.5, 0.5],
        frag_coord: [148.0, 50.0],
        world_pos: [148.0, 50.0],
        normal: [0.0; 3],
        base_img: None,
        linear: false,
    });
    assert_eq!(
        px,
        Some([255, 255, 0, 0]),
        "ripple at rad_max must fade to alpha 0"
    );

    // Explicit rippleFading=0.0 still disables fading
    let u_fade = render.get_or_create_uniform(0, "rippleFading");
    render.set_uniform_f(u_fade, vec![0.0]);
    let prepared_nofade =
        prepare_shader(&graphics, &shader_names, &render, None).expect("shd_ripple should prepare");
    let px_nofade = prepared_nofade.shade_pixel(ShadeInput {
        base: [255; 4],
        tint: [255, 255, 0, 255],
        atlas_uv: [0.5, 0.5],
        frag_coord: [148.0, 50.0],
        world_pos: [148.0, 50.0],
        normal: [0.0; 3],
        base_img: None,
        linear: false,
    });
    assert_eq!(px_nofade, Some([255, 255, 0, 255]));
}

#[test]
fn shd_fakedepth_single_extent_splats_to_both_sides() {
    let graphics = Graphics::default();
    let shader_names = vec![Arc::from("shd_fakedepth")];
    let mut render = RenderState::default();
    render.current_shader = 0;
    let u_extents = render.get_or_create_uniform(0, "iExtents");
    let u_centerx = render.get_or_create_uniform(0, "iCenterX");
    // DELTARUNE Ch4 Titan climb backface pass sends a single float to vec2 iExtents.
    render.set_uniform_f(u_extents, vec![0.21812]);
    render.set_uniform_f(u_centerx, vec![0.5]);
    let prepared = prepare_shader(&graphics, &shader_names, &render, None)
        .expect("shd_fakedepth should prepare");
    match prepared {
        PreparedShader::FakeDepth { extents, center_x } => {
            assert!((extents[0] - 0.21812).abs() < 1e-6);
            assert!((extents[1] - 0.21812).abs() < 1e-6);
            assert!((center_x - 0.5).abs() < 1e-6);
        }
        _ => panic!("expected PreparedShader::FakeDepth"),
    }

    // Opaque tower wall at x in [0.28..0.72], transparent outside (left/right windows).
    let mut rgba = vec![0u8; 64 * 4];
    for x in 18..46 {
        let i = x * 4;
        rgba[i..i + 4].copy_from_slice(&[80, 80, 80, 255]);
    }
    let img = crate::graphics::ImageView {
        width: 64,
        height: 1,
        rgba: &rgba,
    };
    // Pixel on the left side outside the tower (u = 0.20, |u - 0.5| = 0.30 > 0.21812)
    // must remain transparent instead of smearing a solid black cutout over the left window.
    let px = prepared.shade_pixel(ShadeInput {
        base: [0, 0, 0, 0],
        tint: [255, 255, 255, 255],
        atlas_uv: [0.20, 0.5],
        frag_coord: [128.0, 240.0],
        world_pos: [128.0, 240.0],
        normal: [0.0; 3],
        base_img: Some(img),
        linear: false,
    });
    assert_eq!(
        px,
        Some([0, 0, 0, 0]),
        "left side outside iExtents must stay transparent"
    );
}
