use crate::assets::AssetIndex;
use crate::resolver::ScriptParamHints;
use crate::{
    DecompileOptions, DecompileReport, TargetPlatform, decompile_code_to_string_with_hints,
};
use gmvm_core::archive::Archive;
use gmvm_core::program::Program;
use gmvm_core::{Error, Result};
use gmvm_gfx::room_layers::LayerData;
use gmvm_vm::game::GameAssets;
use serde_json::{Value as JsonValue, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// Deterministic UUID-v4-formatted identifier derived from a key string (no external crate needed).
fn det_guid(key: &str) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for &b in key.as_bytes() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 = h2
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(u64::from(b) ^ 0xa5);
    }
    let a = (h1 >> 32) as u32;
    let b = ((h1 >> 16) & 0xffff) as u16;
    let c = (((h1 & 0x0fff) as u16) | 0x4000) as u16;
    let d = (((h2 >> 48) as u16 & 0x3fff) | 0x8000) as u16;
    let e = h2 & 0x0000_ffff_ffff_ffff;
    format!("{a:08x}-{b:04x}-{c:04x}-{d:04x}-{e:012x}")
}

fn sanitize_name(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "unnamed".into() } else { s }
}

fn write_json(path: &Path, val: &JsonValue) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(val)
        .map_err(|e| Error::new(format!("json serialize error: {e}")))?;
    fs::write(path, text)?;
    Ok(())
}

fn write_png_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = File::create(path)?;
    let w = BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width.max(1), height.max(1));
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| Error::new(format!("png header error: {e}")))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| Error::new(format!("png write error: {e}")))?;
    Ok(())
}

fn write_silent_wav(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Minimal 44-byte + 88-byte silent PCM 16-bit mono 44100Hz WAV
    let num_samples: u32 = 44;
    let data_bytes = num_samples * 2;
    let riff_size = 36 + data_bytes;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&44100u32.to_le_bytes()); // sample rate
    buf.extend_from_slice(&(44100u32 * 2).to_le_bytes()); // byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    buf.resize(44 + data_bytes as usize, 0);
    fs::write(path, buf)?;
    Ok(())
}

fn event_file_name(ev_type: u32, ev_sub: u32, objects: &[gmvm_vm::game::Object]) -> String {
    match ev_type {
        0 => format!("Create_{ev_sub}"),
        1 => format!("Destroy_{ev_sub}"),
        2 => format!("Alarm_{ev_sub}"),
        3 => format!("Step_{ev_sub}"),
        4 => {
            let target = objects
                .get(ev_sub as usize)
                .map(|o| sanitize_name(&o.name))
                .unwrap_or_else(|| format!("obj_{ev_sub}"));
            format!("Collision_{target}")
        }
        5 => format!("Keyboard_{ev_sub}"),
        6 => format!("Mouse_{ev_sub}"),
        7 => format!("Other_{ev_sub}"),
        8 => format!("Draw_{ev_sub}"),
        9 => format!("KeyPress_{ev_sub}"),
        10 => format!("KeyRelease_{ev_sub}"),
        12 => format!("CleanUp_{ev_sub}"),
        13 => format!("Gesture_{ev_sub}"),
        14 => format!("PreCreate_{ev_sub}"),
        _ => format!("Event_{ev_type}_{ev_sub}"),
    }
}

/// Export a complete GameMaker LTS 2026 project (`.yyp`, `.yy`, GML, PNG, WAV/OGG, shaders, datafiles, options).
pub(crate) fn export_gm_project(
    data_path: &Path,
    archive: &Archive<'_>,
    program: &Program,
    assets: &AssetIndex,
    options: &DecompileOptions,
) -> Result<DecompileReport> {
    let game_assets = GameAssets::parse(archive, program)?;
    let raw_proj_name = options
        .project_name
        .clone()
        .unwrap_or_else(|| sanitize_name(&program.info.name));
    let project_name = match options.target {
        TargetPlatform::Html5 => format!("{raw_proj_name}_HTML5"),
        TargetPlatform::Linux => format!("{raw_proj_name}_Linux"),
        TargetPlatform::Universal => raw_proj_name,
    };
    let proj_root = options.output_dir.join(&project_name);
    fs::create_dir_all(&proj_root)?;

    let mut report = DecompileReport {
        total_codes: 0,
        decompiled_codes: 0,
        failed_codes: 0,
        total_lines: 0,
        output_dir: proj_root.clone(),
    };
    let param_hints = ScriptParamHints::infer_from_program(program, assets);

    let mut resources: Vec<JsonValue> = Vec::new();
    let mut used_resource_names: BTreeSet<String> = BTreeSet::new();

    let mut add_resource = |name: &str, rel_path: &str| {
        if used_resource_names.insert(name.to_string()) {
            resources.push(json!({
                "id": {
                    "name": name,
                    "path": rel_path,
                }
            }));
        }
    };

    // 1. Texture groups
    let mut tex_groups: Vec<JsonValue> = vec![json!({
        "resourceType": "GMTextureGroup",
        "resourceVersion": "1.3",
        "name": "Default",
        "autocrop": true,
        "border": 2,
        "compressFormat": "bz2",
        "directory": "",
        "groupParent": null,
        "isScaled": true,
        "loadType": "default",
        "mipsToGenerate": 0,
        "targets": -1
    })];
    for tg_name in game_assets.graphics.texture_groups.keys() {
        let clean = sanitize_name(tg_name);
        if !clean.eq_ignore_ascii_case("Default") {
            tex_groups.push(json!({
                "resourceType": "GMTextureGroup",
                "resourceVersion": "1.3",
                "name": clean,
                "autocrop": true,
                "border": 2,
                "compressFormat": "bz2",
                "directory": "",
                "groupParent": null,
                "isScaled": true,
                "loadType": "default",
                "mipsToGenerate": 0,
                "targets": -1
            }));
        }
    }

    // 2. Export Sprites (`SPRT`)
    for (sid, opt_spr) in game_assets.graphics.sprites.iter().enumerate() {
        let Some(spr) = opt_spr.as_ref() else {
            continue;
        };
        let spr_name = sanitize_name(&spr.name);
        let spr_dir = proj_root.join("sprites").join(&spr_name);
        fs::create_dir_all(&spr_dir)?;

        let w = spr.size[0].max(1);
        let h = spr.size[1].max(1);
        let layer_guid = det_guid(&format!("spr_layer:{spr_name}"));
        let mut frames_json = Vec::new();
        let mut keyframes_json = Vec::new();

        let frame_count = spr.frames.len().max(1);
        for fi in 0..frame_count {
            let frame_guid = det_guid(&format!("spr_frame:{spr_name}:{fi}"));
            let rgba = spr
                .frames
                .get(fi)
                .and_then(|&pid| game_assets.graphics.extract_page_rgba(pid, w, h))
                .unwrap_or_else(|| vec![0u8; (w * h * 4) as usize]);

            let main_png = spr_dir.join(format!("{frame_guid}.png"));
            let layer_png = spr_dir
                .join("layers")
                .join(&frame_guid)
                .join(format!("{layer_guid}.png"));
            write_png_rgba(&main_png, w, h, &rgba)?;
            write_png_rgba(&layer_png, w, h, &rgba)?;

            frames_json.push(json!({
                "resourceType": "GMSpriteFrame",
                "resourceVersion": "1.1",
                "name": frame_guid,
            }));
            keyframes_json.push(json!({
                "id": det_guid(&format!("spr_kf:{spr_name}:{fi}")),
                "Key": fi as f64,
                "Length": 1.0,
                "Stretch": false,
                "Disabled": false,
                "IsCreationKey": false,
                "Channels": {
                    "0": {
                        "Id": {
                            "name": frame_guid,
                            "path": format!("sprites/{spr_name}/{spr_name}.yy"),
                        },
                        "resourceVersion": "1.0",
                        "resourceType": "SpriteFrameKeyframe",
                    }
                },
                "resourceVersion": "1.0",
                "resourceType": "Keyframe<SpriteFrameKeyframe>",
            }));
        }

        let (playback_speed, playback_speed_type) = match spr.speed {
            Some((spd, true)) => (spd, 1),
            Some((spd, false)) => (spd, 0),
            None => (30.0, 0),
        };

        let spr_yy = json!({
            "resourceType": "GMSprite",
            "resourceVersion": "1.0",
            "name": spr_name,
            "bbox_bottom": spr.bounds[3],
            "bbox_left": spr.bounds[0],
            "bbox_right": spr.bounds[1],
            "bbox_top": spr.bounds[2],
            "bboxMode": spr.bbox_mode,
            "collisionKind": if spr.sep_masks != 0 { 0 } else { 1 },
            "collisionTolerance": 0,
            "DynamicTexturePage": false,
            "edgeFiltering": false,
            "For3D": false,
            "frames": frames_json,
            "gridX": 0,
            "gridY": 0,
            "height": h,
            "HTile": false,
            "layers": [{
                "resourceType": "GMImageLayer",
                "resourceVersion": "1.0",
                "name": layer_guid,
                "blendMode": 0,
                "displayName": "default",
                "isLocked": false,
                "opacity": 100.0,
                "visible": true,
            }],
            "nineSlice": spr.nineslice.as_ref().map(|ns| json!({
                "resourceType": "GMNineSliceData",
                "resourceVersion": "1.0",
                "bottom": ns.bottom as i32,
                "enabled": ns.enabled,
                "guideColour": [4294902015u32, 4294902015u32, 4294902015u32, 4294902015u32],
                "highlightColour": 1728023040u32,
                "highlightStyle": 0,
                "left": ns.left as i32,
                "right": ns.right as i32,
                "tileMode": ns.tilemode,
                "top": ns.top as i32,
            })),
            "origin": 9,
            "parent": { "name": "Sprites", "path": "folders/Sprites.yy" },
            "preMultiplyAlpha": false,
            "sequence": {
                "resourceType": "GMSequence",
                "resourceVersion": "1.4",
                "name": spr_name,
                "autoRecord": true,
                "backdropHeight": 768,
                "backdropImageOpacity": 0.5,
                "backdropImagePath": "",
                "backdropWidth": 1366,
                "backdropXOffset": 0.0,
                "backdropYOffset": 0.0,
                "events": { "Keyframes": [], "resourceVersion": "1.0", "resourceType": "KeyframeStore<MessageEventKeyframe>" },
                "eventStubScript": null,
                "eventToFunction": {},
                "length": frame_count as f64,
                "lockOrigin": false,
                "moments": { "Keyframes": [], "resourceVersion": "1.0", "resourceType": "KeyframeStore<MomentsEventKeyframe>" },
                "playback": 1,
                "playbackSpeed": playback_speed,
                "playbackSpeedType": playback_speed_type,
                "showBackdrop": true,
                "showBackdropImage": false,
                "timeUnits": 1,
                "tracks": [{
                    "resourceType": "GMSpriteFramesTrack",
                    "resourceVersion": "1.0",
                    "name": "frames",
                    "builtinName": 0,
                    "events": [],
                    "inheritsTrackColour": true,
                    "interpolation": 1,
                    "isCreationTrack": false,
                    "keyframes": {
                        "Keyframes": keyframes_json,
                        "resourceVersion": "1.0",
                        "resourceType": "KeyframeStore<SpriteFrameKeyframe>",
                    },
                    "modifiers": [],
                    "spriteId": null,
                    "trackColour": 0,
                    "tracks": [],
                    "traits": 0,
                }],
                "visibleRange": null,
                "volume": 1.0,
                "xorigin": spr.origin[0] as i32,
                "yorigin": spr.origin[1] as i32,
            },
            "swatchColours": null,
            "swfPrecision": 2.525,
            "textureGroupId": { "name": "Default", "path": "texturegroups/Default" },
            "type": 0,
            "VTile": false,
            "width": w,
        });
        let _ = sid;
        let rel = format!("sprites/{spr_name}/{spr_name}.yy");
        write_json(&proj_root.join(&rel), &spr_yy)?;
        add_resource(&spr_name, &rel);
    }

    // 3. Export Tilesets (`BGND`)
    for (bid, bg) in game_assets.graphics.backgrounds.iter().enumerate() {
        let Some(raw_name) = game_assets.background_names.get(bid) else {
            continue;
        };
        let bg_name = sanitize_name(raw_name);
        let spr_name = format!("{bg_name}_spr");
        if let Some(page) = game_assets.graphics.pages.get(&bg.page) {
            let w = (page.source[2].max(1.0)) as u32;
            let h = (page.source[3].max(1.0)) as u32;
            if let Some(rgba) = game_assets.graphics.extract_page_rgba(bg.page, w, h) {
                let spr_dir = proj_root.join("sprites").join(&spr_name);
                let frame_guid = det_guid(&format!("bg_frame:{spr_name}"));
                let layer_guid = det_guid(&format!("bg_layer:{spr_name}"));
                write_png_rgba(&spr_dir.join(format!("{frame_guid}.png")), w, h, &rgba)?;
                write_png_rgba(
                    &spr_dir
                        .join("layers")
                        .join(&frame_guid)
                        .join(format!("{layer_guid}.png")),
                    w,
                    h,
                    &rgba,
                )?;
                let spr_yy = json!({
                    "resourceType": "GMSprite",
                    "resourceVersion": "1.0",
                    "name": spr_name,
                    "bbox_bottom": h.saturating_sub(1),
                    "bbox_left": 0,
                    "bbox_right": w.saturating_sub(1),
                    "bbox_top": 0,
                    "bboxMode": 0,
                    "collisionKind": 1,
                    "collisionTolerance": 0,
                    "DynamicTexturePage": false,
                    "edgeFiltering": false,
                    "For3D": false,
                    "frames": [{ "resourceType": "GMSpriteFrame", "resourceVersion": "1.1", "name": frame_guid }],
                    "gridX": 0,
                    "gridY": 0,
                    "height": h,
                    "HTile": false,
                    "layers": [{
                        "resourceType": "GMImageLayer",
                        "resourceVersion": "1.0",
                        "name": layer_guid,
                        "blendMode": 0,
                        "displayName": "default",
                        "isLocked": false,
                        "opacity": 100.0,
                        "visible": true,
                    }],
                    "nineSlice": null,
                    "origin": 0,
                    "parent": { "name": "Sprites", "path": "folders/Sprites.yy" },
                    "preMultiplyAlpha": false,
                    "sequence": {
                        "resourceType": "GMSequence",
                        "resourceVersion": "1.4",
                        "name": spr_name,
                        "autoRecord": true,
                        "backdropHeight": 768,
                        "backdropImageOpacity": 0.5,
                        "backdropImagePath": "",
                        "backdropWidth": 1366,
                        "backdropXOffset": 0.0,
                        "backdropYOffset": 0.0,
                        "events": { "Keyframes": [], "resourceVersion": "1.0", "resourceType": "KeyframeStore<MessageEventKeyframe>" },
                        "eventStubScript": null,
                        "eventToFunction": {},
                        "length": 1.0,
                        "lockOrigin": false,
                        "moments": { "Keyframes": [], "resourceVersion": "1.0", "resourceType": "KeyframeStore<MomentsEventKeyframe>" },
                        "playback": 1,
                        "playbackSpeed": 30.0,
                        "playbackSpeedType": 0,
                        "showBackdrop": true,
                        "showBackdropImage": false,
                        "timeUnits": 1,
                        "tracks": [{
                            "resourceType": "GMSpriteFramesTrack",
                            "resourceVersion": "1.0",
                            "name": "frames",
                            "builtinName": 0,
                            "events": [],
                            "inheritsTrackColour": true,
                            "interpolation": 1,
                            "isCreationTrack": false,
                            "keyframes": {
                                "Keyframes": [{
                                    "id": det_guid(&format!("bg_kf:{spr_name}")),
                                    "Key": 0.0,
                                    "Length": 1.0,
                                    "Stretch": false,
                                    "Disabled": false,
                                    "IsCreationKey": false,
                                    "Channels": {
                                        "0": {
                                            "Id": { "name": frame_guid, "path": format!("sprites/{spr_name}/{spr_name}.yy") },
                                            "resourceVersion": "1.0",
                                            "resourceType": "SpriteFrameKeyframe",
                                        }
                                    },
                                    "resourceVersion": "1.0",
                                    "resourceType": "Keyframe<SpriteFrameKeyframe>",
                                }],
                                "resourceVersion": "1.0",
                                "resourceType": "KeyframeStore<SpriteFrameKeyframe>",
                            },
                            "modifiers": [],
                            "spriteId": null,
                            "trackColour": 0,
                            "tracks": [],
                            "traits": 0,
                        }],
                        "visibleRange": null,
                        "volume": 1.0,
                        "xorigin": 0,
                        "yorigin": 0,
                    },
                    "swatchColours": null,
                    "swfPrecision": 2.525,
                    "textureGroupId": { "name": "Default", "path": "texturegroups/Default" },
                    "type": 0,
                    "VTile": false,
                    "width": w,
                });
                let spr_rel = format!("sprites/{spr_name}/{spr_name}.yy");
                write_json(&proj_root.join(&spr_rel), &spr_yy)?;
                add_resource(&spr_name, &spr_rel);

                let ts_yy = json!({
                    "resourceType": "GMTileSet",
                    "resourceVersion": "1.0",
                    "name": bg_name,
                    "autoTileSets": [],
                    "macroPageTiles": { "SerialiseHeight": 0, "SerialiseWidth": 0, "TileSerialiseData": [] },
                    "out_columns": bg.columns.max(1),
                    "out_tilehborder": bg.border[0],
                    "out_tilevborder": bg.border[1],
                    "parent": { "name": "Tile Sets", "path": "folders/Tile Sets.yy" },
                    "spriteId": { "name": spr_name, "path": spr_rel },
                    "spriteNoExport": true,
                    "textureGroupId": { "name": "Default", "path": "texturegroups/Default" },
                    "tile_count": bg.tiles.len().max(1),
                    "tileAnimation": { "FrameData": bg.tiles, "SerialiseFrameCount": bg.frames.max(1) },
                    "tileAnimationFrames": [],
                    "tileAnimationSpeed": if bg.frame_us > 0 { 1_000_000.0 / bg.frame_us as f64 } else { 15.0 },
                    "tileHeight": bg.tile_size[1].max(1),
                    "tilehsep": bg.separation[0],
                    "tilevsep": bg.separation[1],
                    "tileWidth": bg.tile_size[0].max(1),
                    "tilexoff": 0,
                    "tileyoff": 0,
                });
                let ts_dir = proj_root.join("tilesets").join(&bg_name);
                write_png_rgba(&ts_dir.join("output_tileset.png"), w, h, &rgba)?;
                let ts_rel = format!("tilesets/{bg_name}/{bg_name}.yy");
                write_json(&proj_root.join(&ts_rel), &ts_yy)?;
                add_resource(&bg_name, &ts_rel);
            }
        }
    }

    // 3b. Export Fonts (`FONT` chunk -> `fonts/<name>/<name>.yy` + `<name>.png`)
    for font_opt in &game_assets.graphics.fonts {
        let Some(gmvm_gfx::fonts::Font::Atlas {
            name,
            font_name,
            size,
            bold,
            italic,
            first,
            last,
            page,
            glyphs,
            ..
        }) = font_opt
        else {
            continue;
        };
        let fname = sanitize_name(name);
        if let Some(pg) = game_assets.graphics.pages.get(page) {
            let w = (pg.source[2].max(1.0).round() as u32).max(1);
            let h = (pg.source[3].max(1.0).round() as u32).max(1);
            if let Some(rgba) = game_assets.graphics.extract_page_rgba(*page, w, h) {
                let fdir = proj_root.join("fonts").join(&fname);
                write_png_rgba(&fdir.join(format!("{fname}.png")), w, h, &rgba)?;
                let mut glyph_map = serde_json::Map::new();
                let mut sorted_glyphs: Vec<(u32, &gmvm_gfx::fonts::Glyph)> =
                    glyphs.iter().map(|(&ch, g)| (ch as u32, g)).collect();
                sorted_glyphs.sort_by_key(|(cp, _)| *cp);
                for (cp, g) in sorted_glyphs {
                    glyph_map.insert(
                        cp.to_string(),
                        json!({
                            "character": cp,
                            "h": g.rect[3],
                            "offset": g.offset,
                            "shift": g.shift,
                            "w": g.rect[2],
                            "x": g.rect[0],
                            "y": g.rect[1],
                        }),
                    );
                }
                let f_yy = json!({
                    "resourceType": "GMFont",
                    "resourceVersion": "1.0",
                    "name": fname,
                    "hinting": 0,
                    "glyphOperations": 0,
                    "interpreter": 0,
                    "pointRounding": 0,
                    "fontName": format!("{font_name} - DO NOT EDIT IN GAMEMAKER"),
                    "size": size.abs().max(1.0),
                    "bold": bold,
                    "italic": italic,
                    "charset": 1,
                    "AntiAlias": 0,
                    "first": first,
                    "last": last,
                    "sampleText": "abcdef ABCDEF 0123456789",
                    "includeTTF": false,
                    "TTFName": "",
                    "textureGroupId": { "name": "Default", "path": "texturegroups/Default" },
                    "ascenderOffset": 0,
                    "glyphs": glyph_map,
                    "kerningPairs": [],
                    "ranges": [{ "lower": first, "upper": last }],
                    "regenerateBitmap": false,
                    "canGenerateBitmap": false,
                    "maintainGms1Font": false,
                    "parent": { "name": "Fonts", "path": "folders/Fonts.yy" },
                });
                let f_rel = format!("fonts/{fname}/{fname}.yy");
                write_json(&proj_root.join(&f_rel), &f_yy)?;
                add_resource(&fname, &f_rel);
            }
        }
    }

    // 4. Export Scripts (`gml_GlobalScript_*` & legacy `SCPT`)
    let mut exported_scripts: BTreeSet<String> = BTreeSet::new();
    for (cid, code) in program.codes.iter().enumerate() {
        if assets.code_parents[cid].is_some() {
            continue;
        }
        let raw_script = if let Some(s) = code.name.strip_prefix("gml_GlobalScript_") {
            sanitize_name(s)
        } else if program.info.legacy_scripts() && code.name.starts_with("gml_Script_") {
            sanitize_name(code.name.strip_prefix("gml_Script_").unwrap_or(&code.name))
        } else {
            continue;
        };
        let script_name = if raw_script.starts_with(|c: char| c.is_ascii_digit()) {
            format!("scr_{raw_script}")
        } else {
            raw_script
        };
        if !exported_scripts.insert(script_name.clone()) {
            continue;
        }
        report.total_codes += 1;
        let gml = match decompile_code_to_string_with_hints(
            program,
            assets,
            cid,
            options.target,
            Some(&param_hints),
        ) {
            Ok(s) => {
                report.decompiled_codes += 1;
                report.total_lines += s.lines().count();
                s
            }
            Err(err) => {
                report.failed_codes += 1;
                format!("// Decompilation failed: {err}\n")
            }
        };
        let gml = if script_name == "snd_init"
            && gml.contains("_mystream = audio_create_stream(initsongvar);")
        {
            if options.target == TargetPlatform::Html5 {
                // HTML5 browser URLs: normalize slashes and prevent `../mus/` traversal
                gml.replace(
                    "_mystream = audio_create_stream(initsongvar);",
                    r#"initsongvar = string_replace_all(initsongvar, "\\", "/");
    initsongvar = string_replace(initsongvar, "../mus/", "mus/");
    _mystream = audio_create_stream(initsongvar);"#,
                )
            } else if matches!(
                options.target,
                TargetPlatform::Linux | TargetPlatform::Universal
            ) && !gml.contains("string_lower(initsongvar)")
            {
                // Linux case-insensitive mus/ lookup fallback
                gml.replace(
                    "_mystream = audio_create_stream(initsongvar);",
                    r#"if (!file_exists(initsongvar) && file_exists(string_lower(initsongvar)))
    {
        initsongvar = string_lower(initsongvar);
    }
    _mystream = audio_create_stream(initsongvar);"#,
                )
            } else {
                gml
            }
        } else {
            gml
        };
        let scr_dir = proj_root.join("scripts").join(&script_name);
        fs::create_dir_all(&scr_dir)?;
        fs::write(scr_dir.join(format!("{script_name}.gml")), gml)?;
        let scr_yy = json!({
            "resourceType": "GMScript",
            "resourceVersion": "1.0",
            "name": script_name,
            "isCompatibility": false,
            "isDnD": false,
            "parent": { "name": "Scripts", "path": "folders/Scripts.yy" },
        });
        let rel = format!("scripts/{script_name}/{script_name}.yy");
        write_json(&proj_root.join(&rel), &scr_yy)?;
        add_resource(&script_name, &rel);
    }

    // 5. Export Objects (`OBJT`) + all events
    for obj in &game_assets.objects {
        let obj_name = sanitize_name(&obj.name);
        let obj_dir = proj_root.join("objects").join(&obj_name);
        fs::create_dir_all(&obj_dir)?;

        let mut event_list = Vec::new();
        let mut sorted_events: Vec<((u32, u32), &Vec<usize>)> =
            obj.events.iter().map(|(&k, v)| (k, v)).collect();
        sorted_events.sort_by_key(|&(k, _)| k);

        for ((ev_type, ev_sub), code_ids) in sorted_events {
            let mut combined_gml = String::new();
            for &cid in code_ids {
                report.total_codes += 1;
                match decompile_code_to_string_with_hints(
                    program,
                    assets,
                    cid,
                    options.target,
                    Some(&param_hints),
                ) {
                    Ok(s) => {
                        report.decompiled_codes += 1;
                        report.total_lines += s.lines().count();
                        combined_gml.push_str(&s);
                    }
                    Err(err) => {
                        report.failed_codes += 1;
                        combined_gml.push_str(&format!("// Decompilation failed: {err}\n"));
                    }
                }
            }
            let ev_file = event_file_name(ev_type, ev_sub, &game_assets.objects);
            fs::write(obj_dir.join(format!("{ev_file}.gml")), combined_gml)?;

            let collision_obj = if ev_type == 4 {
                game_assets.objects.get(ev_sub as usize).map(|co| {
                    let cn = sanitize_name(&co.name);
                    json!({ "name": cn, "path": format!("objects/{cn}/{cn}.yy") })
                })
            } else {
                None
            };
            event_list.push(json!({
                "resourceType": "GMEvent",
                "resourceVersion": "1.0",
                "name": "",
                "collisionObjectId": collision_obj,
                "eventNum": if ev_type == 4 { 0 } else { ev_sub },
                "eventType": ev_type,
                "isDnD": false,
            }));
        }

        let sprite_ref = (obj.sprite >= 0)
            .then(|| assets.sprites.get(obj.sprite as usize))
            .flatten()
            .map(|n| {
                let sn = sanitize_name(n);
                json!({ "name": sn, "path": format!("sprites/{sn}/{sn}.yy") })
            });
        let mask_ref = (obj.mask >= 0)
            .then(|| assets.sprites.get(obj.mask as usize))
            .flatten()
            .map(|n| {
                let sn = sanitize_name(n);
                json!({ "name": sn, "path": format!("sprites/{sn}/{sn}.yy") })
            });
        let parent_ref = (obj.parent >= 0)
            .then(|| game_assets.objects.get(obj.parent as usize))
            .flatten()
            .map(|p| {
                let pn = sanitize_name(&p.name);
                json!({ "name": pn, "path": format!("objects/{pn}/{pn}.yy") })
            });

        let obj_yy = json!({
            "resourceType": "GMObject",
            "resourceVersion": "1.0",
            "name": obj_name,
            "eventList": event_list,
            "managed": true,
            "overriddenProperties": [],
            "parent": { "name": "Objects", "path": "folders/Objects.yy" },
            "parentObjectId": parent_ref,
            "persistent": obj.persistent,
            "physicsAngularDamping": 0.1,
            "physicsDensity": 0.5,
            "physicsFriction": 0.2,
            "physicsGroup": 1,
            "physicsKinematic": false,
            "physicsLinearDamping": 0.1,
            "physicsObject": false,
            "physicsRestitution": 0.1,
            "physicsSensor": false,
            "physicsShape": 1,
            "physicsShapePoints": [],
            "physicsStartAwake": true,
            "properties": [],
            "solid": obj.solid,
            "spriteId": sprite_ref,
            "spriteMaskId": mask_ref,
            "visible": obj.visible,
        });
        let rel = format!("objects/{obj_name}/{obj_name}.yy");
        write_json(&proj_root.join(&rel), &obj_yy)?;
        add_resource(&obj_name, &rel);
    }

    // 6. Export Shaders (`SHDR`)
    for (idx, sh_name) in game_assets.shader_names.iter().enumerate() {
        let name = sanitize_name(sh_name);
        let sh_dir = proj_root.join("shaders").join(&name);
        fs::create_dir_all(&sh_dir)?;
        let (vsh, fsh) = game_assets
            .shader_sources
            .get(idx)
            .map(|s| {
                let v = if !s.glsl_es_vertex.is_empty() {
                    s.glsl_es_vertex.as_str()
                } else {
                    s.glsl_vertex.as_str()
                };
                let fr = if !s.glsl_es_fragment.is_empty() {
                    s.glsl_es_fragment.as_str()
                } else {
                    s.glsl_fragment.as_str()
                };
                (v, fr)
            })
            .unwrap_or(("", ""));
        fs::write(sh_dir.join(format!("{name}.vsh")), vsh)?;
        fs::write(sh_dir.join(format!("{name}.fsh")), fsh)?;
        let sh_yy = json!({
            "resourceType": "GMShader",
            "resourceVersion": "1.0",
            "name": name,
            "parent": { "name": "Shaders", "path": "folders/Shaders.yy" },
            "type": 1,
        });
        let rel = format!("shaders/{name}/{name}.yy");
        write_json(&proj_root.join(&rel), &sh_yy)?;
        add_resource(&name, &rel);
    }

    // 7. Export Paths (`PATH`)
    for opt_path in &game_assets.paths {
        let Some(p) = opt_path.as_ref() else {
            continue;
        };
        let pname = sanitize_name(&p.name);
        let pts: Vec<JsonValue> = p
            .points
            .iter()
            .map(|pt| json!({ "speed": pt[2], "x": pt[0], "y": pt[1] }))
            .collect();
        let path_yy = json!({
            "resourceType": "GMPath",
            "resourceVersion": "1.0",
            "name": pname,
            "closed": p.closed,
            "kind": if p.smooth { 1 } else { 0 },
            "parent": { "name": "Paths", "path": "folders/Paths.yy" },
            "points": pts,
            "precision": p.precision,
        });
        let rel = format!("paths/{pname}/{pname}.yy");
        write_json(&proj_root.join(&rel), &path_yy)?;
        add_resource(&pname, &rel);
    }

    // 7b. Export Animation Curves (`ACRV`)
    let channel_palette: [u32; 6] = [
        4290799884, 4281083598, 4294940672, 4286299807, 4294923520, 4284928767,
    ];
    for opt_curve in &game_assets.anim_curves {
        let Some(curve) = opt_curve.as_ref() else {
            continue;
        };
        let cname = sanitize_name(&curve.name);
        let channels_json: Vec<JsonValue> = curve
            .channels
            .iter()
            .enumerate()
            .map(|(ci, ch)| {
                let pts: Vec<JsonValue> = ch
                    .points
                    .iter()
                    .map(|pt| {
                        json!({
                            "th0": pt.bezier_x0,
                            "th1": pt.bezier_x1,
                            "tv0": pt.bezier_y0,
                            "tv1": pt.bezier_y1,
                            "x": pt.x,
                            "y": pt.y,
                        })
                    })
                    .collect();
                json!({
                    "resourceType": "GMAnimCurveChannel",
                    "resourceVersion": "1.0",
                    "name": ch.name.as_ref(),
                    "colour": channel_palette[ci % channel_palette.len()],
                    "points": pts,
                    "visible": true,
                })
            })
            .collect();
        let fn_type = curve.channels.first().map(|c| c.curve_type).unwrap_or(0);
        let curve_yy = json!({
            "resourceType": "GMAnimCurve",
            "resourceVersion": "1.2",
            "name": cname,
            "channels": channels_json,
            "function": fn_type,
            "parent": { "name": "Animation Curves", "path": "folders/Animation Curves.yy" },
        });
        let rel = format!("animcurves/{cname}/{cname}.yy");
        write_json(&proj_root.join(&rel), &curve_yy)?;
        add_resource(&cname, &rel);
    }

    // 8. Export Sounds (`SOND` + `AUDO` + `AGRP` + external files)
    let audio_groups = export_sounds(
        data_path,
        archive,
        &proj_root,
        options.mus_dir.as_deref(),
        &mut add_resource,
    )?;

    // 9. Export Rooms (`ROOM`) + Layers + Creation Codes
    for room in &game_assets.rooms {
        let rname = sanitize_name(&room.name);
        let room_dir = proj_root.join("rooms").join(&rname);
        fs::create_dir_all(&room_dir)?;

        let mut creation_code_file = String::new();
        if let Some(cid) = room.creation {
            report.total_codes += 1;
            let gml = match decompile_code_to_string_with_hints(
                program,
                assets,
                cid,
                options.target,
                Some(&param_hints),
            ) {
                Ok(s) => {
                    report.decompiled_codes += 1;
                    report.total_lines += s.lines().count();
                    s
                }
                Err(err) => {
                    report.failed_codes += 1;
                    format!("// Decompilation failed: {err}\n")
                }
            };
            fs::write(room_dir.join("RoomCreationCode.gml"), gml)?;
            creation_code_file = format!("${{project_dir}}/rooms/{rname}/RoomCreationCode.gml");
        }

        // Index placements by instance ID so each Instance layer gets its instances cleanly
        let mut placements_by_id: BTreeMap<i32, &gmvm_vm::game::Placement> = BTreeMap::new();
        for p in &room.placements {
            placements_by_id.insert(p.id, p);
        }

        let mut layers_json = Vec::new();
        let mut inst_creation_order = Vec::new();
        for layer in &room.layers {
            let depth = if options.target == TargetPlatform::Html5 {
                layer.depth.clamp(-15999, 15999)
            } else {
                layer.depth
            };
            let lname = sanitize_name(&layer.name);
            match &layer.data {
                LayerData::Instances(ids) => {
                    let mut insts_json = Vec::new();
                    for &iid in ids {
                        let Some(p) = placements_by_id.get(&iid) else {
                            continue;
                        };
                        let Some(obj) = game_assets.objects.get(p.obj as usize) else {
                            continue;
                        };
                        let oname = sanitize_name(&obj.name);
                        let inst_name = format!("inst_{:08X}", p.id as u32);
                        let mut has_cc = false;
                        if let Some(cid) = p.creation {
                            report.total_codes += 1;
                            let gml = match decompile_code_to_string_with_hints(
                                program,
                                assets,
                                cid,
                                options.target,
                                Some(&param_hints),
                            ) {
                                Ok(s) => {
                                    report.decompiled_codes += 1;
                                    report.total_lines += s.lines().count();
                                    s
                                }
                                Err(err) => {
                                    report.failed_codes += 1;
                                    format!("// Decompilation failed: {err}\n")
                                }
                            };
                            fs::write(
                                room_dir.join(format!("InstanceCreationCode_{inst_name}.gml")),
                                gml,
                            )?;
                            has_cc = true;
                        }
                        inst_creation_order.push(json!({
                            "name": inst_name,
                            "path": format!("rooms/{rname}/{rname}.yy"),
                        }));
                        insts_json.push(json!({
                            "resourceType": "GMRInstance",
                            "resourceVersion": "1.0",
                            "name": inst_name,
                            "colour": p.color,
                            "frozen": false,
                            "hasCreationCode": has_cc,
                            "ignore": false,
                            "imageIndex": p.image_index as i32,
                            "imageSpeed": p.image_speed,
                            "inheritCode": false,
                            "inheritedItemId": null,
                            "inheritItemSettings": false,
                            "isDnd": false,
                            "objectId": { "name": oname, "path": format!("objects/{oname}/{oname}.yy") },
                            "properties": [],
                            "rotation": p.rotation,
                            "scaleX": p.scale[0],
                            "scaleY": p.scale[1],
                            "x": p.position[0],
                            "y": p.position[1],
                        }));
                    }
                    layers_json.push(json!({
                        "resourceType": "GMRInstanceLayer",
                        "resourceVersion": "1.0",
                        "name": lname,
                        "depth": depth,
                        "effectEnabled": layer.fx_enabled,
                        "effectType": null,
                        "gridX": 32,
                        "gridY": 32,
                        "hierarchyFrozen": false,
                        "inheritLayerDepth": false,
                        "inheritLayerSettings": false,
                        "inheritSubLayers": true,
                        "inheritVisibility": true,
                        "instances": insts_json,
                        "layers": [],
                        "properties": [],
                        "userdefinedDepth": true,
                        "visible": layer.visible,
                    }));
                }
                LayerData::Background(bg) => {
                    let spr_ref = (bg.asset >= 0)
                        .then(|| assets.sprites.get(bg.asset as usize))
                        .flatten()
                        .map(|n| {
                            let sn = sanitize_name(n);
                            json!({ "name": sn, "path": format!("sprites/{sn}/{sn}.yy") })
                        });
                    layers_json.push(json!({
                        "resourceType": "GMRBackgroundLayer",
                        "resourceVersion": "1.0",
                        "name": lname,
                        "animationFPS": bg.speed,
                        "animationSpeedType": if bg.per_step { 1 } else { 0 },
                        "colour": bg.tint,
                        "depth": depth,
                        "effectEnabled": layer.fx_enabled,
                        "effectType": null,
                        "gridX": 32,
                        "gridY": 32,
                        "hierarchyFrozen": false,
                        "hspeed": layer.speed[0],
                        "htiled": bg.tiled[0],
                        "inheritLayerDepth": false,
                        "inheritLayerSettings": false,
                        "inheritSubLayers": true,
                        "inheritVisibility": true,
                        "layers": [],
                        "properties": [],
                        "spriteId": spr_ref,
                        "stretch": bg.stretch,
                        "userdefinedAnimFPS": false,
                        "userdefinedDepth": true,
                        "visible": layer.visible && bg.visible,
                        "vspeed": layer.speed[1],
                        "vtiled": bg.tiled[1],
                        "x": layer.position[0] as i32,
                        "y": layer.position[1] as i32,
                    }));
                }
                LayerData::TileMap(tm) => {
                    let ts_ref = (tm.tileset >= 0)
                        .then(|| game_assets.background_names.get(tm.tileset as usize))
                        .flatten()
                        .map(|n| {
                            let tn = sanitize_name(n);
                            json!({ "name": tn, "path": format!("tilesets/{tn}/{tn}.yy") })
                        });
                    layers_json.push(json!({
                        "resourceType": "GMRTileLayer",
                        "resourceVersion": "1.0",
                        "name": lname,
                        "depth": depth,
                        "effectEnabled": layer.fx_enabled,
                        "effectType": null,
                        "gridX": 32,
                        "gridY": 32,
                        "hierarchyFrozen": false,
                        "inheritLayerDepth": false,
                        "inheritLayerSettings": false,
                        "inheritSubLayers": true,
                        "inheritVisibility": true,
                        "layers": [],
                        "properties": [],
                        "tiles": {
                            "SerialiseHeight": tm.height,
                            "SerialiseWidth": tm.width,
                            "TileSerialiseData": tm.cells,
                        },
                        "tilesetId": ts_ref,
                        "userdefinedDepth": true,
                        "visible": layer.visible,
                        "x": tm.position[0] as i32,
                        "y": tm.position[1] as i32,
                    }));
                }
                LayerData::Assets { sprites, .. } => {
                    let mut assets_json = Vec::new();
                    for (si, sp) in sprites.iter().enumerate() {
                        let Some(sn_raw) = assets.sprites.get(sp.sprite as usize) else {
                            continue;
                        };
                        let sn = sanitize_name(sn_raw);
                        assets_json.push(json!({
                            "resourceType": "GMRSpriteGraphic",
                            "resourceVersion": "1.0",
                            "name": format!("graphic_{lname}_{si}"),
                            "animationSpeed": sp.speed,
                            "colour": sp.tint,
                            "frameIndex": sp.frame,
                            "headPosition": sp.frame,
                            "hTile": false,
                            "inheritedItemId": null,
                            "inheritItemSettings": false,
                            "rotation": sp.angle,
                            "scaleX": sp.scale[0],
                            "scaleY": sp.scale[1],
                            "spriteId": { "name": sn, "path": format!("sprites/{sn}/{sn}.yy") },
                            "vTile": false,
                            "x": sp.position[0],
                            "y": sp.position[1],
                        }));
                    }
                    layers_json.push(json!({
                        "resourceType": "GMRAssetLayer",
                        "resourceVersion": "1.0",
                        "name": lname,
                        "assets": assets_json,
                        "depth": depth,
                        "effectEnabled": layer.fx_enabled,
                        "effectType": null,
                        "gridX": 32,
                        "gridY": 32,
                        "hierarchyFrozen": false,
                        "inheritLayerDepth": false,
                        "inheritLayerSettings": false,
                        "inheritSubLayers": true,
                        "inheritVisibility": true,
                        "layers": [],
                        "properties": [],
                        "userdefinedDepth": true,
                        "visible": layer.visible,
                    }));
                }
                LayerData::Empty => {}
            }
        }

        let mut views_json = Vec::with_capacity(8);
        for vi in 0..8 {
            if let Some(v) = room.views.get(vi) {
                let target_ref = (v.target >= 0)
                    .then(|| game_assets.objects.get(v.target as usize))
                    .flatten()
                    .map(|o| {
                        let on = sanitize_name(&o.name);
                        json!({ "name": on, "path": format!("objects/{on}/{on}.yy") })
                    });
                views_json.push(json!({
                    "hborder": v.border[0],
                    "hport": v.port_height,
                    "hspeed": v.speed[0],
                    "hview": v.height,
                    "inherit": false,
                    "objectId": target_ref,
                    "vborder": v.border[1],
                    "visible": v.visible,
                    "vspeed": v.speed[1],
                    "wport": v.port_width,
                    "wview": v.width,
                    "xport": v.port_x,
                    "xview": v.x,
                    "yport": v.port_y,
                    "yview": v.y,
                }));
            } else {
                views_json.push(json!({
                    "hborder": 32, "hport": 480, "hspeed": -1, "hview": 480,
                    "inherit": false, "objectId": null, "vborder": 32, "visible": false,
                    "vspeed": -1, "wport": 640, "wview": 640, "xport": 0, "xview": 0, "yport": 0, "yview": 0,
                }));
            }
        }

        let room_yy = json!({
            "resourceType": "GMRoom",
            "resourceVersion": "1.0",
            "name": rname,
            "creationCodeFile": creation_code_file,
            "inheritCode": false,
            "inheritCreationOrder": false,
            "inheritLayers": false,
            "instanceCreationOrder": inst_creation_order,
            "isDnd": false,
            "layers": layers_json,
            "parent": { "name": "Rooms", "path": "folders/Rooms.yy" },
            "parentRoom": null,
            "physicsSettings": {
                "inheritPhysicsSettings": false,
                "PhysicsWorld": false,
                "PhysicsWorldGravityX": 0.0,
                "PhysicsWorldGravityY": 10.0,
                "PhysicsWorldPixToMetres": 0.1,
            },
            "roomSettings": {
                "Height": room.height,
                "inheritRoomSettings": false,
                "persistent": room.persistent,
                "Width": room.width,
            },
            "sequenceId": null,
            "views": views_json,
            "viewSettings": {
                "clearDisplayBuffer": room.clear,
                "clearViewBackground": false,
                "enableViews": room.views_enabled,
                "inheritViewSettings": false,
            },
            "volume": 1.0,
        });
        let rel = format!("rooms/{rname}/{rname}.yy");
        write_json(&proj_root.join(&rel), &room_yy)?;
        add_resource(&rname, &rel);
    }

    // 10. Copy Included Datafiles (`lang/`, `vid/`, `mus/`, external `.ogg`/`.ini`/`.txt`/`.json`)
    let included_files = export_datafiles(data_path, &proj_root, options.mus_dir.as_deref())?;

    // 11. Platform Options (`options/main/`, `windows/`, `linux/`, `mac/`, `android/`, `html5/`)
    export_options(&proj_root, program, options.target)?;

    // 12. RoomOrderNodes matching `program.info.room_order`
    let mut room_order_nodes = Vec::new();
    let mut seen_rooms = BTreeSet::new();
    for &rid in &program.info.room_order {
        if let Some(r) = game_assets.rooms.get(rid as usize) {
            let rn = sanitize_name(&r.name);
            if seen_rooms.insert(rn.clone()) {
                room_order_nodes.push(json!({
                    "roomId": { "name": rn, "path": format!("rooms/{rn}/{rn}.yy") }
                }));
            }
        }
    }
    for r in &game_assets.rooms {
        let rn = sanitize_name(&r.name);
        if seen_rooms.insert(rn.clone()) {
            room_order_nodes.push(json!({
                "roomId": { "name": rn, "path": format!("rooms/{rn}/{rn}.yy") }
            }));
        }
    }

    // 13. Folders
    let folder_names = [
        "Sprites",
        "Tile Sets",
        "Sounds",
        "Paths",
        "Scripts",
        "Shaders",
        "Fonts",
        "Animation Curves",
        "Objects",
        "Rooms",
    ];
    let folders_json: Vec<JsonValue> = folder_names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            json!({
                "resourceType": "GMFolder",
                "resourceVersion": "1.0",
                "name": name,
                "folderPath": format!("folders/{name}.yy"),
                "order": i,
            })
        })
        .collect();

    // 14. Root `<project_name>.yyp`
    let yyp = json!({
        "resourceType": "GMProject",
        "resourceVersion": "1.6",
        "name": project_name,
        "AudioGroups": audio_groups,
        "configs": { "children": [], "name": "Default" },
        "defaultScriptType": 1,
        "Folders": folders_json,
        "IncludedFiles": included_files,
        "isEcma": false,
        "LibraryEmitters": [],
        "MetaData": { "IDEVersion": "2022.0.3.85" },
        "resources": resources,
        "RoomOrderNodes": room_order_nodes,
        "TextureGroups": tex_groups,
    });
    write_json(&proj_root.join(format!("{project_name}.yyp")), &yyp)?;

    Ok(report)
}

fn export_sounds(
    data_path: &Path,
    archive: &Archive<'_>,
    proj_root: &Path,
    mus_dir: Option<&Path>,
    add_resource: &mut impl FnMut(&str, &str),
) -> Result<Vec<JsonValue>> {
    let mut group_names: Vec<String> = Vec::new();
    if archive.has(b"AGRP") {
        for ptr in archive.list(b"AGRP")? {
            let mut c = archive.at(b"AGRP", ptr)?;
            let name = archive.string(c.pointer()?)?;
            group_names.push(sanitize_name(&name));
        }
    }
    if group_names.is_empty() {
        group_names.push("audiogroup_default".into());
    }
    let audio_groups_json: Vec<JsonValue> = group_names
        .iter()
        .map(|gn| {
            json!({
                "resourceType": "GMAudioGroup",
                "resourceVersion": "1.3",
                "name": gn,
                "targets": -1,
            })
        })
        .collect();

    // Load embedded AUDO blobs from main archive
    let mut audo_blobs: Vec<&[u8]> = Vec::new();
    if archive.has(b"AUDO") {
        for ptr in archive.list(b"AUDO")? {
            let mut c = archive.at(b"AUDO", ptr)?;
            let len = c.uint()? as usize;
            let bytes = c.take(len)?;
            audo_blobs.push(bytes);
        }
    }

    let game_dir = data_path.parent().unwrap_or_else(|| Path::new("."));

    if archive.has(b"SOND") {
        for ptr in archive.list(b"SOND")? {
            let mut c = archive.at(b"SOND", ptr)?;
            let name = sanitize_name(&archive.string(c.pointer()?)?);
            let _flags = c.uint()?;
            let _ext_str = archive.string(c.pointer()?).unwrap_or_default();
            let file_name = archive.string(c.pointer()?).unwrap_or_default();
            let _effects = c.uint()?;
            let volume = f32::from_bits(c.uint()?) as f64;
            let pitch = f32::from_bits(c.uint()?) as f64;
            let group_id = c.int()?;
            let audio_id = c.int()?;

            let group_name = group_names
                .get(group_id.max(0) as usize)
                .cloned()
                .unwrap_or_else(|| "audiogroup_default".into());

            let snd_dir = proj_root.join("sounds").join(&name);
            fs::create_dir_all(&snd_dir)?;

            // Locate audio bytes: embedded AUDO (group 0) -> external file in game_dir / mus_dir -> silent WAV
            let mut sound_ext = "wav";
            let mut sound_channels: u32 = 1;
            let mut sound_sample_rate: u32 = 44100;
            if group_id == 0 && audio_id >= 0 && (audio_id as usize) < audo_blobs.len() {
                let data = audo_blobs[audio_id as usize];
                if data.starts_with(b"OggS") {
                    sound_ext = "ogg";
                }
                let (ch, sr) = detect_audio_format(data);
                sound_channels = ch;
                sound_sample_rate = sr;
                fs::write(snd_dir.join(format!("{name}.{sound_ext}")), data)?;
            } else {
                // Check external file
                let candidates: Vec<PathBuf> = [
                    game_dir.join(file_name.as_ref()),
                    game_dir.join(format!("{name}.ogg")),
                    game_dir.join(format!("{name}.wav")),
                ]
                .into_iter()
                .chain(mus_dir.into_iter().flat_map(|m| {
                    [
                        m.join(file_name.as_ref()),
                        m.join(format!("{name}.ogg")),
                        m.join(format!("{name}.wav")),
                    ]
                }))
                .collect();
                if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
                    let ext = found
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("ogg")
                        .to_ascii_lowercase();
                    sound_ext = if ext == "ogg" { "ogg" } else { "wav" };
                    if let Ok(bytes) = fs::read(&found) {
                        let (ch, sr) = detect_audio_format(&bytes);
                        sound_channels = ch;
                        sound_sample_rate = sr;
                        fs::write(snd_dir.join(format!("{name}.{sound_ext}")), &bytes)?;
                    } else {
                        fs::copy(&found, snd_dir.join(format!("{name}.{sound_ext}")))?;
                    }
                } else {
                    write_silent_wav(&snd_dir.join(format!("{name}.wav")))?;
                }
            }

            let snd_yy = json!({
                "resourceType": "GMSound",
                "resourceVersion": "1.0",
                "name": name,
                "audioGroupId": {
                    "name": group_name,
                    "path": format!("audiogroups/{group_name}"),
                },
                "bitDepth": 1,
                "bitRate": 128,
                "compression": if sound_ext == "ogg" { 1 } else { 0 },
                "conversionMode": 0,
                "duration": 0.0,
                "parent": { "name": "Sounds", "path": "folders/Sounds.yy" },
                "preload": false,
                "sampleRate": sound_sample_rate,
                "soundFile": format!("{name}.{sound_ext}"),
                "type": if sound_channels >= 2 { 1 } else { 0 },
                "volume": volume.clamp(0.0, 1.0),
                "pitch": pitch,
            });
            let rel = format!("sounds/{name}/{name}.yy");
            write_json(&proj_root.join(&rel), &snd_yy)?;
            add_resource(&name, &rel);
        }
    }

    Ok(audio_groups_json)
}

fn export_datafiles(
    data_path: &Path,
    proj_root: &Path,
    mus_dir: Option<&Path>,
) -> Result<Vec<JsonValue>> {
    let mut included = Vec::new();
    let game_dir = data_path.parent().unwrap_or_else(|| Path::new("."));
    let datafiles_root = proj_root.join("datafiles");
    fs::create_dir_all(&datafiles_root)?;

    let mut copy_dir_recursive = |src: &Path, subdir: &str| -> Result<()> {
        if !src.is_dir() {
            return Ok(());
        }
        let mut stack = vec![(src.to_path_buf(), PathBuf::from(subdir))];
        while let Some((cur_src, cur_rel)) = stack.pop() {
            let dst_dir = datafiles_root.join(&cur_rel);
            fs::create_dir_all(&dst_dir)?;
            for entry in fs::read_dir(&cur_src)? {
                let entry = entry?;
                let p = entry.path();
                let fname = entry.file_name();
                if p.is_dir() {
                    stack.push((p, cur_rel.join(&fname)));
                } else if p.is_file() {
                    fs::copy(&p, dst_dir.join(&fname))?;
                    let rel_dir = cur_rel.to_string_lossy().replace('\\', "/");
                    included.push(json!({
                        "resourceType": "GMIncludedFile",
                        "resourceVersion": "1.0",
                        "name": fname.to_string_lossy(),
                        "CopyToMask": -1,
                        "filePath": format!("datafiles/{rel_dir}"),
                    }));
                }
            }
        }
        Ok(())
    };

    for sub in ["lang", "vid"] {
        copy_dir_recursive(&game_dir.join(sub), sub)?;
    }
    if let Some(m) = mus_dir {
        copy_dir_recursive(m, "mus")?;
    } else {
        copy_dir_recursive(&game_dir.join("mus"), "mus")?;
    }

    // Copy top-level external `.ogg` / `.txt` / `.json` / `.ini` files next to `data.win`
    if let Ok(entries) = fs::read_dir(game_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "ogg" | "json" | "txt") {
                let fname = entry.file_name();
                fs::copy(&p, datafiles_root.join(&fname))?;
                included.push(json!({
                    "resourceType": "GMIncludedFile",
                    "resourceVersion": "1.0",
                    "name": fname.to_string_lossy(),
                    "CopyToMask": -1,
                    "filePath": "datafiles",
                }));
            }
        }
    }

    Ok(included)
}

fn export_options(proj_root: &Path, program: &Program, target: TargetPlatform) -> Result<()> {
    let display_name = if program.info.display_name.is_empty() {
        program.info.name.as_ref()
    } else {
        program.info.display_name.as_ref()
    };
    let fps = program.info.fps.max(30.0) as u32;

    write_json(
        &proj_root.join("options/main/options_main.yy"),
        &json!({
            "resourceType": "GMMainOptions",
            "resourceVersion": "1.4",
            "name": "Main",
            "option_author": "",
            "option_collision_compatibility": false,
            "option_copy_on_write_enabled": false,
            "option_draw_colour": 4294967295u32,
            "option_gameguid": det_guid(&format!("gameguid:{}", program.info.name)),
            "option_gameid": program.info.game_id.to_string(),
            "option_game_speed": fps,
            "option_mips_for_3d_textures": false,
            "option_sci_usesci": false,
            "option_spine_licence": false,
            "option_steam_app_id": "0",
            "option_template_description": null,
            "option_template_icon": "${base_options_dir}/main/template_icon.png",
            "option_template_image": "${base_options_dir}/main/template_image.png",
            "option_window_colour": 255,
        }),
    )?;

    write_json(
        &proj_root.join("options/linux/options_linux.yy"),
        &json!({
            "resourceType": "GMLinuxOptions",
            "resourceVersion": "1.0",
            "name": "Linux",
            "option_linux_allow_fullscreen": true,
            "option_linux_display_cursor": true,
            "option_linux_display_name": display_name,
            "option_linux_interpolate_pixels": false,
            "option_linux_resize_window": true,
            "option_linux_scale": 0,
            "option_linux_start_fullscreen": false,
            "option_linux_sync": true,
            "option_linux_texture_page": "2048x2048",
        }),
    )?;

    write_json(
        &proj_root.join("options/windows/options_windows.yy"),
        &json!({
            "resourceType": "GMWindowsOptions",
            "resourceVersion": "1.1",
            "name": "Windows",
            "option_windows_allow_fullscreen_switching": true,
            "option_windows_display_cursor": true,
            "option_windows_display_name": display_name,
            "option_windows_interpolate_pixels": false,
            "option_windows_resize_window": true,
            "option_windows_scale": 0,
            "option_windows_start_fullscreen": false,
            "option_windows_texture_page": "2048x2048",
            "option_windows_vsync": true,
        }),
    )?;

    write_json(
        &proj_root.join("options/mac/options_mac.yy"),
        &json!({
            "resourceType": "GMMacOptions",
            "resourceVersion": "1.0",
            "name": "macOS",
            "option_mac_allow_fullscreen": true,
            "option_mac_display_cursor": true,
            "option_mac_display_name": display_name,
            "option_mac_interpolate_pixels": false,
            "option_mac_resize_window": true,
            "option_mac_scale": 0,
            "option_mac_start_fullscreen": false,
            "option_mac_texture_page": "2048x2048",
            "option_mac_vsync": true,
        }),
    )?;

    write_json(
        &proj_root.join("options/android/options_android.yy"),
        &json!({
            "resourceType": "GMAndroidOptions",
            "resourceVersion": "1.0",
            "name": "Android",
            "option_android_display_name": display_name,
            "option_android_interpolate_pixels": false,
            "option_android_orient_landscape": true,
            "option_android_orient_landscape_flipped": true,
            "option_android_orient_portrait": false,
            "option_android_scale": 0,
            "option_android_texture_page": "2048x2048",
        }),
    )?;

    // HTML5 options (with GM LTS 2026 safe obfuscate=true, pretty_print=false)
    let _ = target;
    write_json(
        &proj_root.join("options/html5/options_html5.yy"),
        &json!({
            "resourceType": "GMHtml5Options",
            "resourceVersion": "1.0",
            "name": "HTML5",
            "option_html5_allow_fullscreen": true,
            "option_html5_browser_title": display_name,
            "option_html5_centregame": true,
            "option_html5_display_cursor": true,
            "option_html5_flurry_enable": false,
            "option_html5_flurry_id": "",
            "option_html5_foldername": "html5game",
            "option_html5_google_analytics_enable": false,
            "option_html5_google_tracking_id": "",
            "option_html5_icon": "${base_options_dir}/html5/fav.ico",
            "option_html5_index": "use_default",
            "option_html5_interpolate_pixels": false,
            "option_html5_jsprepend": "",
            "option_html5_loadingbar": "",
            "option_html5_localrunalert": true,
            "option_html5_outputdebugtoconsole": false,
            "option_html5_outputname": "index.html",
            "option_html5_scale": 0,
            "option_html5_splash_png": "${base_options_dir}/html5/splash.png",
            "option_html5_texture_page": "2048x2048",
            "option_html5_usebuiltinfont": true,
            "option_html5_usebuiltinparticles": true,
            "option_html5_usesplash": false,
            "option_html5_version": "1.0.0.0",
            "option_html5_webgl": 2,
        }),
    )?;

    Ok(())
}

/// Inspects WAV (`RIFF`/`fmt `) or Ogg Vorbis (`vorbis`) headers to extract `(channels, sample_rate)`.
fn detect_audio_format(bytes: &[u8]) -> (u32, u32) {
    // WAV: RIFF....WAVE -> scan chunks for `fmt `
    if bytes.len() >= 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        let mut pos = 12usize;
        while pos + 8 <= bytes.len() {
            let chunk_id = &bytes[pos..pos + 4];
            let chunk_sz = u32::from_le_bytes([
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]) as usize;
            if chunk_id == b"fmt " && pos + 16 <= bytes.len() {
                let ch = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]) as u32;
                let sr = u32::from_le_bytes([
                    bytes[pos + 12],
                    bytes[pos + 13],
                    bytes[pos + 14],
                    bytes[pos + 15],
                ]);
                if ch >= 1 && sr >= 8000 {
                    return (ch, sr);
                }
            }
            pos = pos
                .saturating_add(8)
                .saturating_add(chunk_sz + (chunk_sz & 1));
        }
    }
    // Ogg Vorbis: locate `vorbis` identification header
    if bytes.len() >= 44 && &bytes[0..4] == b"OggS" {
        let limit = bytes.len().min(128);
        if let Some(rel) = bytes[..limit].windows(7).position(|w| w == b"vorbis") {
            let hdr = rel + 7;
            if hdr + 9 <= bytes.len() {
                let ch = bytes[hdr + 4] as u32;
                let sr = u32::from_le_bytes([
                    bytes[hdr + 5],
                    bytes[hdr + 6],
                    bytes[hdr + 7],
                    bytes[hdr + 8],
                ]);
                if ch >= 1 && sr >= 8000 {
                    return (ch, sr);
                }
            }
        }
    }
    (1, 44100)
}
