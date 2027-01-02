use super::helpers::*;
use super::*;
use crate::Program;

fn test_vm() -> Vm {
    Vm::new(Program {
        info: crate::program::GameInfo {
            bytecode: 17,
            name: Arc::from("test"),
            display_name: Arc::from("test"),
            game_id: 1,
            version: [2023, 1, 0, 0],
            header_version: [2, 0, 0, 0],
            width: 640,
            height: 480,
            fps: 60.0,
            last_instance: 100_000,
            room_order: vec![],
        },
        strings: vec![],
        symbols: vec![],
        bodies: vec![],
        codes: vec![],
        chunks: std::collections::BTreeMap::new(),
        scripts: vec![],
        initializers: vec![],
        names: FxHashMap::default(),
    })
}

#[test]
fn buffer_sizeof_fill_surface_and_hashes() {
    let mut vm = test_vm();
    let ctx = Context::default();
    // buffer_sizeof bugfix: f16(7)=2, u64(12)=8, f64(9)=8, f32(8)=4
    assert_eq!(
        vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(7)], 0)
            .unwrap()
            .id(),
        2
    );
    assert_eq!(
        vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(8)], 0)
            .unwrap()
            .id(),
        4
    );
    assert_eq!(
        vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(9)], 0)
            .unwrap()
            .id(),
        8
    );
    assert_eq!(
        vm.call_builtin("buffer_sizeof", &ctx, vec![Value::Int(12)], 0)
            .unwrap()
            .id(),
        8
    );

    // buffer_fill typed u16 (kind 3)
    let buf = vm
        .call_builtin(
            "buffer_create",
            &ctx,
            vec![Value::Int(8), Value::Int(0), Value::Int(1)],
            0,
        )
        .unwrap();
    vm.call_builtin(
        "buffer_fill",
        &ctx,
        vec![
            buf.clone(),
            Value::Int(0),
            Value::Int(3),
            Value::Int(0x1234),
            Value::Int(8),
        ],
        0,
    )
    .unwrap();
    assert_eq!(
        vm.call_builtin(
            "buffer_peek",
            &ctx,
            vec![buf.clone(), Value::Int(2), Value::Int(3)],
            0
        )
        .unwrap()
        .id(),
        0x1234
    );

    // buffer_get_surface / buffer_set_surface
    let surf = vm
        .call_builtin(
            "surface_create",
            &ctx,
            vec![Value::Int(2), Value::Int(1)],
            0,
        )
        .unwrap();
    vm.call_builtin(
        "buffer_poke",
        &ctx,
        vec![buf.clone(), Value::Int(0), Value::Int(1), Value::Int(10)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "buffer_poke",
        &ctx,
        vec![buf.clone(), Value::Int(1), Value::Int(1), Value::Int(20)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "buffer_poke",
        &ctx,
        vec![buf.clone(), Value::Int(2), Value::Int(1), Value::Int(30)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "buffer_poke",
        &ctx,
        vec![buf.clone(), Value::Int(3), Value::Int(1), Value::Int(255)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "buffer_set_surface",
        &ctx,
        vec![buf.clone(), surf.clone(), Value::Int(0)],
        0,
    )
    .unwrap();
    assert_eq!(
        vm.world.surface(surf.id()).unwrap().pixel(0, 0),
        [10, 20, 30, 255]
    );

    // MD5 / SHA-1
    assert_eq!(
        vm.call_builtin(
            "md5_string_utf8",
            &ctx,
            vec![Value::Text(Arc::from("abc"))],
            0
        )
        .unwrap()
        .to_string(),
        "900150983cd24fb0d6963f7d28e17f72"
    );
    assert_eq!(
        vm.call_builtin(
            "sha1_string_utf8",
            &ctx,
            vec![Value::Text(Arc::from("abc"))],
            0
        )
        .unwrap()
        .to_string(),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
}

#[test]
fn ds_map_nested_json_post_pre_and_grid_suite() {
    let mut vm = test_vm();
    let ctx = Context::default();

    // ds_map_set_post returns old value; ds_map_set_pre returns new value
    let m = vm.call_builtin("ds_map_create", &ctx, vec![], 0).unwrap();
    vm.call_builtin(
        "ds_map_set",
        &ctx,
        vec![m.clone(), Value::Text(Arc::from("k")), Value::Int(5)],
        0,
    )
    .unwrap();
    let old = vm
        .call_builtin(
            "ds_map_set_post",
            &ctx,
            vec![m.clone(), Value::Text(Arc::from("k")), Value::Int(6)],
            0,
        )
        .unwrap();
    assert_eq!(old.id(), 5);
    let cur = vm
        .call_builtin(
            "ds_map_set_pre",
            &ctx,
            vec![m.clone(), Value::Text(Arc::from("k")), Value::Int(7)],
            0,
        )
        .unwrap();
    assert_eq!(cur.id(), 7);

    // Nested ds_map_add_list + json_encode
    let list = vm.call_builtin("ds_list_create", &ctx, vec![], 0).unwrap();
    vm.call_builtin(
        "ds_list_add",
        &ctx,
        vec![list.clone(), Value::Int(10), Value::Text(Arc::from("hi"))],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "ds_map_add_list",
        &ctx,
        vec![m.clone(), Value::Text(Arc::from("arr")), list.clone()],
        0,
    )
    .unwrap();
    let encoded = vm
        .call_builtin("json_encode", &ctx, vec![m.clone()], 0)
        .unwrap()
        .to_string();
    assert!(encoded.contains("\"arr\":[10,\"hi\"]"));
    assert!(encoded.contains("\"k\":7"));

    // ds_list_write / ds_list_read
    let serialized = vm
        .call_builtin("ds_list_write", &ctx, vec![list.clone()], 0)
        .unwrap();
    let list2 = vm.call_builtin("ds_list_create", &ctx, vec![], 0).unwrap();
    vm.call_builtin("ds_list_read", &ctx, vec![list2.clone(), serialized], 0)
        .unwrap();
    assert_eq!(
        vm.call_builtin("ds_list_size", &ctx, vec![list2.clone()], 0)
            .unwrap()
            .id(),
        2
    );
    assert_eq!(
        vm.call_builtin(
            "ds_list_find_value",
            &ctx,
            vec![list2.clone(), Value::Int(1)],
            0
        )
        .unwrap()
        .to_string(),
        "hi"
    );

    // ds_grid reversed set_region + sum/mean/disk/sort
    let g = vm
        .call_builtin(
            "ds_grid_create",
            &ctx,
            vec![Value::Int(4), Value::Int(4)],
            0,
        )
        .unwrap();
    vm.call_builtin(
        "ds_grid_set_region",
        &ctx,
        vec![
            g.clone(),
            Value::Int(2),
            Value::Int(2),
            Value::Int(1),
            Value::Int(1),
            Value::Int(5),
        ],
        0,
    )
    .unwrap();
    assert_eq!(
        vm.call_builtin(
            "ds_grid_get_sum",
            &ctx,
            vec![
                g.clone(),
                Value::Int(0),
                Value::Int(0),
                Value::Int(3),
                Value::Int(3)
            ],
            0
        )
        .unwrap()
        .real(),
        20.0
    );
    assert_eq!(
        vm.call_builtin(
            "ds_grid_value_exists",
            &ctx,
            vec![
                g.clone(),
                Value::Int(0),
                Value::Int(0),
                Value::Int(3),
                Value::Int(3),
                Value::Int(5)
            ],
            0
        )
        .unwrap()
        .truth(),
        true
    );
}

#[test]
fn array_sort_strings_hsv_and_input_clear() {
    let mut vm = test_vm();
    let ctx = Context::default();

    // array_sort handles strings properly
    let arr = Value::array(vec![
        Value::Text(Arc::from("cherry")),
        Value::Text(Arc::from("apple")),
        Value::Text(Arc::from("banana")),
    ]);
    vm.call_builtin("array_sort", &ctx, vec![arr.clone(), Value::Bool(true)], 0)
        .unwrap();
    if let Value::Array(items) = &arr {
        let v: Vec<String> = items.borrow().iter().map(Value::to_string).collect();
        assert_eq!(v, vec!["apple", "banana", "cherry"]);
    }

    // keyboard_clear clears down AND pressed
    vm.key(65, true);
    assert!(
        vm.call_builtin("keyboard_check_pressed", &ctx, vec![Value::Int(65)], 0)
            .unwrap()
            .truth()
    );
    vm.call_builtin("keyboard_clear", &ctx, vec![Value::Int(65)], 0)
        .unwrap();
    assert!(
        !vm.call_builtin("keyboard_check", &ctx, vec![Value::Int(65)], 0)
            .unwrap()
            .truth()
    );
    assert!(
        !vm.call_builtin("keyboard_check_pressed", &ctx, vec![Value::Int(65)], 0)
            .unwrap()
            .truth()
    );

    // make_color_hsv(0, 255, 255) == pure red (0x0000ff), hue 128 == cyan (0xffff00)
    assert_eq!(
        vm.call_builtin(
            "make_color_hsv",
            &ctx,
            vec![Value::Int(0), Value::Int(255), Value::Int(255)],
            0
        )
        .unwrap()
        .id(),
        0x0000ff
    );
    assert_eq!(
        vm.call_builtin(
            "make_color_hsv",
            &ctx,
            vec![Value::Int(128), Value::Int(255), Value::Int(255)],
            0
        )
        .unwrap()
        .id(),
        0xffff00
    );

    // CollisionShape accuracy
    let box_rect = [10.0, 10.0, 20.0, 20.0];
    assert!(!CollisionShape::Circle([0.0, 0.0], 10.0).intersects_rect(box_rect));
    assert!(CollisionShape::Circle([15.0, 5.0], 6.0).intersects_rect(box_rect));
    assert!(!CollisionShape::Line([0.0, 0.0], [10.0, 5.0]).intersects_rect(box_rect));
    assert!(CollisionShape::Line([0.0, 0.0], [25.0, 25.0]).intersects_rect(box_rect));
}

#[test]
fn first_class_builtins_animcurve_and_mp_grid() {
    let mut vm = test_vm();
    let ctx = Context::default();

    // First-class built-in function reference (Chapter 5 obj_lerpvar pattern)
    let lerp_ref = Value::Builtin(Arc::from("lerp"));
    assert!(
        vm.call_builtin("is_callable", &ctx, vec![lerp_ref.clone()], 0)
            .unwrap()
            .truth()
    );
    assert_eq!(
        vm.call_builtin("typeof", &ctx, vec![lerp_ref.clone()], 0)
            .unwrap()
            .to_string(),
        "method"
    );
    let lerped = vm
        .call_value(
            lerp_ref.clone(),
            Value::Undefined,
            &ctx,
            vec![Value::Real(10.0), Value::Real(20.0), Value::Real(0.25)],
            0,
        )
        .unwrap();
    assert!((lerped.real() - 12.5).abs() < 1e-9);

    // Bound method wrapping a built-in function
    let bound = vm
        .call_builtin("method", &ctx, vec![Value::Undefined, lerp_ref], 0)
        .unwrap();
    assert!(
        vm.call_builtin("is_method", &ctx, vec![bound.clone()], 0)
            .unwrap()
            .truth()
    );
    let lerped2 = vm
        .call_builtin(
            "method_call",
            &ctx,
            vec![
                bound,
                Value::array(vec![Value::Real(0.0), Value::Real(100.0), Value::Real(0.5)]),
            ],
            0,
        )
        .unwrap();
    assert!((lerped2.real() - 50.0).abs() < 1e-9);

    // AnimCurve evaluation (linear + smooth + bezier)
    vm.world
        .assets
        .anim_curves
        .push(Some(crate::game::AnimCurve {
            name: Arc::from("ac_test"),
            channels: vec![
                crate::game::AnimCurveChannel {
                    name: Arc::from("lin"),
                    curve_type: 0,
                    iterations: 16,
                    points: vec![
                        crate::game::AnimCurvePoint {
                            x: 0.0,
                            y: 0.0,
                            bezier_x0: 0.0,
                            bezier_y0: 0.0,
                            bezier_x1: 0.0,
                            bezier_y1: 0.0,
                        },
                        crate::game::AnimCurvePoint {
                            x: 1.0,
                            y: 10.0,
                            bezier_x0: 0.0,
                            bezier_y0: 0.0,
                            bezier_x1: 0.0,
                            bezier_y1: 0.0,
                        },
                    ],
                },
                crate::game::AnimCurveChannel {
                    name: Arc::from("bez"),
                    curve_type: 2,
                    iterations: 16,
                    points: vec![
                        crate::game::AnimCurvePoint {
                            x: 0.0,
                            y: 0.0,
                            bezier_x0: 0.0,
                            bezier_y0: 0.0,
                            bezier_x1: 0.5,
                            bezier_y1: 0.0,
                        },
                        crate::game::AnimCurvePoint {
                            x: 1.0,
                            y: 1.0,
                            bezier_x0: -0.5,
                            bezier_y0: 0.0,
                            bezier_x1: 0.0,
                            bezier_y1: 0.0,
                        },
                    ],
                },
            ],
        }));
    assert!(
        vm.call_builtin("animcurve_exists", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth()
    );
    let lin_ch = vm
        .call_builtin(
            "animcurve_get_channel",
            &ctx,
            vec![Value::Int(0), Value::Text(Arc::from("lin"))],
            0,
        )
        .unwrap();
    let lin_val = vm
        .call_builtin(
            "animcurve_channel_evaluate",
            &ctx,
            vec![lin_ch, Value::Real(0.4)],
            0,
        )
        .unwrap()
        .real();
    assert!((lin_val - 4.0).abs() < 1e-6);

    let bez_ch = vm
        .call_builtin(
            "animcurve_get_channel",
            &ctx,
            vec![Value::Int(0), Value::Text(Arc::from("bez"))],
            0,
        )
        .unwrap();
    let bez_mid = vm
        .call_builtin(
            "animcurve_channel_evaluate",
            &ctx,
            vec![bez_ch, Value::Real(0.5)],
            0,
        )
        .unwrap()
        .real();
    assert!((bez_mid - 0.5).abs() < 1e-4);

    // mp_grid A* pathfinding around a wall
    let grid = vm
        .call_builtin(
            "mp_grid_create",
            &ctx,
            vec![
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Int(5),
                Value::Int(5),
                Value::Real(10.0),
                Value::Real(10.0),
            ],
            0,
        )
        .unwrap();
    // Block column x=2 for y=0..=3, leaving y=4 open
    for y in 0..=3 {
        vm.call_builtin(
            "mp_grid_add_cell",
            &ctx,
            vec![grid.clone(), Value::Int(2), Value::Int(y)],
            0,
        )
        .unwrap();
    }
    let path = vm.call_builtin("path_add", &ctx, vec![], 0).unwrap();
    let ok = vm
        .call_builtin(
            "mp_grid_path",
            &ctx,
            vec![
                grid.clone(),
                path.clone(),
                Value::Real(5.0),
                Value::Real(5.0),
                Value::Real(45.0),
                Value::Real(5.0),
                Value::Bool(false),
            ],
            0,
        )
        .unwrap()
        .truth();
    assert!(ok);
    let npts = vm
        .call_builtin("path_get_number", &ctx, vec![path.clone()], 0)
        .unwrap()
        .id();
    assert!(npts >= 5);
    // Block the last opening (2,4) -> path must fail
    vm.call_builtin(
        "mp_grid_add_cell",
        &ctx,
        vec![grid.clone(), Value::Int(2), Value::Int(4)],
        0,
    )
    .unwrap();
    let ok2 = vm
        .call_builtin(
            "mp_grid_path",
            &ctx,
            vec![
                grid,
                path,
                Value::Real(5.0),
                Value::Real(5.0),
                Value::Real(45.0),
                Value::Real(5.0),
                Value::Bool(false),
            ],
            0,
        )
        .unwrap()
        .truth();
    assert!(!ok2);
}

#[test]
fn particles_gpu_state_view_surfaces_nineslice_and_layer_fx() {
    let mut vm = test_vm();
    let ctx = Context::default();

    // 1. Particle system: type properties, emitter burst, step/death spawning, manual update & drawit
    let sys = vm
        .call_builtin("part_system_create", &ctx, vec![], 0)
        .unwrap();
    vm.call_builtin(
        "part_system_automatic_update",
        &ctx,
        vec![sys.clone(), Value::Bool(false)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "part_system_automatic_draw",
        &ctx,
        vec![sys.clone(), Value::Bool(false)],
        0,
    )
    .unwrap();
    let pt = vm
        .call_builtin("part_type_create", &ctx, vec![], 0)
        .unwrap();
    let death_pt = vm
        .call_builtin("part_type_create", &ctx, vec![], 0)
        .unwrap();
    vm.call_builtin("part_type_shape", &ctx, vec![pt.clone(), Value::Int(2)], 0)
        .unwrap();
    vm.call_builtin(
        "part_type_life",
        &ctx,
        vec![pt.clone(), Value::Int(2), Value::Int(2)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "part_type_life",
        &ctx,
        vec![death_pt.clone(), Value::Int(5), Value::Int(5)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "part_type_death",
        &ctx,
        vec![pt.clone(), Value::Int(2), death_pt.clone()],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "part_type_color2",
        &ctx,
        vec![pt.clone(), Value::Int(0x0000ff), Value::Int(0xff0000)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "part_type_alpha2",
        &ctx,
        vec![pt.clone(), Value::Real(1.0), Value::Real(0.5)],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "part_type_blend",
        &ctx,
        vec![pt.clone(), Value::Bool(true)],
        0,
    )
    .unwrap();
    let em = vm
        .call_builtin("part_emitter_create", &ctx, vec![sys.clone()], 0)
        .unwrap();
    vm.call_builtin(
        "part_emitter_region",
        &ctx,
        vec![
            sys.clone(),
            em.clone(),
            Value::Real(4.0),
            Value::Real(8.0),
            Value::Real(4.0),
            Value::Real(8.0),
            Value::Int(0),
            Value::Int(0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "part_emitter_burst",
        &ctx,
        vec![sys.clone(), em.clone(), pt.clone(), Value::Int(3)],
        0,
    )
    .unwrap();
    assert_eq!(
        vm.call_builtin("part_particles_count", &ctx, vec![sys.clone()], 0)
            .unwrap()
            .id(),
        3
    );
    // Draw into a surface with part_system_drawit -> must paint non-zero pixels
    let surf = vm
        .call_builtin(
            "surface_create",
            &ctx,
            vec![Value::Int(16), Value::Int(16)],
            0,
        )
        .unwrap();
    vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
        .unwrap();
    vm.call_builtin("part_system_drawit", &ctx, vec![sys.clone()], 0)
        .unwrap();
    vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
        .unwrap();
    assert!(
        vm.world
            .surface(surf.id())
            .unwrap()
            .pixels()
            .chunks_exact(4)
            .any(|p| p[3] > 0)
    );
    // Two updates expire the 3 parent particles -> each spawns 2 death particles = 6 total!
    vm.call_builtin("part_system_update", &ctx, vec![sys.clone()], 0)
        .unwrap();
    assert_eq!(
        vm.call_builtin("part_particles_count", &ctx, vec![sys.clone()], 0)
            .unwrap()
            .id(),
        3
    );
    vm.call_builtin("part_system_update", &ctx, vec![sys.clone()], 0)
        .unwrap();
    assert_eq!(
        vm.call_builtin("part_particles_count", &ctx, vec![sys.clone()], 0)
            .unwrap()
            .id(),
        6
    );

    // 2. gpu_get_state / gpu_set_state roundtrip
    vm.world.render.raster.set_blend_mode(1);
    vm.world.render.raster.linear = true;
    vm.world.render.raster.color_mask = [true, false, true, false];
    let st = vm.call_builtin("gpu_get_state", &ctx, vec![], 0).unwrap();
    vm.world.render.raster = Default::default();
    assert!(!vm.world.render.raster.linear);
    vm.call_builtin("gpu_set_state", &ctx, vec![st], 0).unwrap();
    assert!(vm.world.render.raster.linear);
    assert!(vm.world.render.raster.is_add_blend());
    assert_eq!(
        vm.world.render.raster.color_mask,
        [true, false, true, false]
    );

    // 3. view_set_surface_id / view_get_surface_id & camera scripts
    assert_eq!(
        vm.call_builtin("view_get_surface_id", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .id(),
        -1
    );
    vm.call_builtin(
        "view_set_surface_id",
        &ctx,
        vec![Value::Int(0), surf.clone()],
        0,
    )
    .unwrap();
    assert_eq!(
        vm.call_builtin("view_get_surface_id", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .id(),
        surf.id()
    );
    let cam = vm.call_builtin("camera_create", &ctx, vec![], 0).unwrap();
    let cb = Value::Builtin(Arc::from("lerp"));
    vm.call_builtin(
        "camera_set_begin_script",
        &ctx,
        vec![cam.clone(), cb.clone()],
        0,
    )
    .unwrap();
    assert!(matches!(
        vm.call_builtin("camera_get_begin_script", &ctx, vec![cam], 0)
            .unwrap(),
        Value::Builtin(_)
    ));

    // 4. Nine-slice sprite stretched drawing preserves unstretched corners
    vm.world.render.raster = Default::default();
    let mut spr_canvas = crate::graphics::Canvas::new(3, 3).unwrap();
    spr_canvas.clear(Color(0x00ff00), 1.0); // green center/edges
    spr_canvas.plot(0, 0, [255, 0, 0, 255]); // red top-left corner
    spr_canvas.plot(2, 2, [0, 0, 255, 255]); // blue bottom-right corner
    let spr_id = vm
        .world
        .assets
        .graphics
        .new_sprite(spr_canvas, [0.0, 0.0])
        .unwrap();
    let ns = vm
        .call_builtin("sprite_nineslice_create", &ctx, vec![], 0)
        .unwrap();
    if let Value::Struct(s) = &ns {
        let mut b = s.borrow_mut();
        b.insert(Arc::from("enabled"), Value::Bool(true));
        b.insert(Arc::from("left"), Value::Real(1.0));
        b.insert(Arc::from("top"), Value::Real(1.0));
        b.insert(Arc::from("right"), Value::Real(1.0));
        b.insert(Arc::from("bottom"), Value::Real(1.0));
    }
    vm.call_builtin(
        "sprite_set_nineslice",
        &ctx,
        vec![Value::Int(spr_id), ns],
        0,
    )
    .unwrap();
    let out_surf = vm
        .call_builtin(
            "surface_create",
            &ctx,
            vec![Value::Int(6), Value::Int(6)],
            0,
        )
        .unwrap();
    vm.call_builtin("surface_set_target", &ctx, vec![out_surf.clone()], 0)
        .unwrap();
    vm.call_builtin(
        "draw_sprite_stretched",
        &ctx,
        vec![
            Value::Int(spr_id),
            Value::Int(0),
            Value::Real(0.0),
            Value::Real(0.0),
            Value::Real(6.0),
            Value::Real(6.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
        .unwrap();
    let dst = vm.world.surface(out_surf.id()).unwrap();
    assert_eq!(dst.pixel(0, 0), [255, 0, 0, 255]); // 1x1 red corner stays 1x1!
    assert_eq!(dst.pixel(1, 0), [0, 255, 0, 255]); // top edge is green, not stretched red!
    assert_eq!(dst.pixel(5, 5), [0, 0, 255, 255]); // 1x1 blue corner at (5,5)!
    assert_eq!(dst.pixel(4, 5), [0, 255, 0, 255]);

    // 5. Layer FX state
    let lid = vm
        .call_builtin(
            "layer_create",
            &ctx,
            vec![Value::Int(0), Value::Text(Arc::from("fx_l"))],
            0,
        )
        .unwrap();
    let fx = vm
        .call_builtin(
            "fx_create",
            &ctx,
            vec![Value::Text(Arc::from("_filter_tintfilter"))],
            0,
        )
        .unwrap();
    vm.call_builtin(
        "fx_set_parameter",
        &ctx,
        vec![
            fx.clone(),
            Value::Text(Arc::from("g_TintCol")),
            Value::Real(0.5),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin("layer_set_fx", &ctx, vec![lid.clone(), fx.clone()], 0)
        .unwrap();
    assert!(
        vm.call_builtin("layer_fx_is_enabled", &ctx, vec![lid.clone()], 0)
            .unwrap()
            .truth()
    );
    vm.call_builtin(
        "layer_enable_fx",
        &ctx,
        vec![lid.clone(), Value::Bool(false)],
        0,
    )
    .unwrap();
    assert!(
        !vm.call_builtin("layer_fx_is_enabled", &ctx, vec![lid.clone()], 0)
            .unwrap()
            .truth()
    );

    // 6. Fast key tap (keydown + keyup before tick) remains visible to keyboard_check for 1 tick
    vm.key(90, true);
    vm.key(90, false);
    assert!(
        vm.call_builtin("keyboard_check", &ctx, vec![Value::Int(90)], 0)
            .unwrap()
            .truth()
    );
    assert!(
        vm.call_builtin("keyboard_check_pressed", &ctx, vec![Value::Int(90)], 0)
            .unwrap()
            .truth()
    );
    vm.world.input.end_tick();
    assert!(
        !vm.call_builtin("keyboard_check", &ctx, vec![Value::Int(90)], 0)
            .unwrap()
            .truth()
    );
    assert!(
        vm.call_builtin("keyboard_check_released", &ctx, vec![Value::Int(90)], 0)
            .unwrap()
            .truth()
    );

    // 7. camera ID 0 is reserved for camera_get_default() (room size),
    // room view cameras use 1..=8, and camera_create() starts at 9+
    assert_eq!(
        vm.call_builtin("camera_get_default", &ctx, vec![], 0)
            .unwrap()
            .id(),
        0
    );
    let user_cam = vm
        .call_builtin("camera_create", &ctx, vec![], 0)
        .unwrap()
        .id();
    assert!(user_cam >= 9);
    vm.world
        .render
        .set_default_camera(crate::render_state::Camera {
            width: 640.0,
            height: 240.0,
            ..Default::default()
        });
    let room_cam = vm.world.render.set_room_camera(
        0,
        crate::render_state::Camera {
            width: 320.0,
            height: 240.0,
            ..Default::default()
        },
    );
    assert_eq!(room_cam, 1);
    assert_eq!(
        vm.call_builtin("camera_get_view_width", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .real(),
        640.0
    );
    assert_eq!(
        vm.call_builtin("camera_get_view_width", &ctx, vec![Value::Int(room_cam)], 0)
            .unwrap()
            .real(),
        320.0
    );

    // 8. NineSlice Repeat tilemode (like bg_schoollobby_floor) tiles instead of stretching
    let mut tile_spr = crate::graphics::Canvas::new(2, 2).unwrap();
    tile_spr.plot(0, 0, [255, 0, 0, 255]);
    tile_spr.plot(1, 0, [0, 255, 0, 255]);
    tile_spr.plot(0, 1, [0, 0, 255, 255]);
    tile_spr.plot(1, 1, [255, 255, 0, 255]);
    let tiled_id = vm
        .world
        .assets
        .graphics
        .new_sprite(tile_spr, [0.0, 0.0])
        .unwrap();
    vm.world.assets.graphics.set_sprite_nineslice(
        tiled_id,
        Some(crate::graphics::NineSlice {
            enabled: true,
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            tilemode: [0, 0, 0, 0, 1],
        }),
    );
    let tile_surf = vm
        .call_builtin(
            "surface_create",
            &ctx,
            vec![Value::Int(4), Value::Int(4)],
            0,
        )
        .unwrap();
    vm.call_builtin("surface_set_target", &ctx, vec![tile_surf.clone()], 0)
        .unwrap();
    vm.call_builtin(
        "draw_sprite_ext",
        &ctx,
        vec![
            Value::Int(tiled_id),
            Value::Int(0),
            Value::Real(0.0),
            Value::Real(0.0),
            Value::Real(2.0),
            Value::Real(2.0),
            Value::Real(0.0),
            Value::Int(0x00ff_ffff),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
        .unwrap();
    let td = vm.world.surface(tile_surf.id()).unwrap();
    assert_eq!(td.pixel(0, 0), [255, 0, 0, 255]);
    assert_eq!(td.pixel(1, 0), [0, 255, 0, 255]);
    assert_eq!(td.pixel(2, 0), [255, 0, 0, 255]); // repeated, NOT stretched red!
    assert_eq!(td.pixel(3, 3), [255, 255, 0, 255]);

    // 9. NineSlice Repeat past 4096px boundary (1x1 sprite onto 5000x1 target)
    let mut px1 = crate::graphics::Canvas::new(1, 1).unwrap();
    px1.plot(0, 0, [12, 34, 56, 255]);
    let px1_id = vm
        .world
        .assets
        .graphics
        .new_sprite(px1, [0.0, 0.0])
        .unwrap();
    vm.world.assets.graphics.set_sprite_nineslice(
        px1_id,
        Some(crate::graphics::NineSlice {
            enabled: true,
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            tilemode: [0, 0, 0, 0, 1],
        }),
    );
    let wide_surf = vm
        .call_builtin(
            "surface_create",
            &ctx,
            vec![Value::Int(5000), Value::Int(1)],
            0,
        )
        .unwrap();
    vm.call_builtin("surface_set_target", &ctx, vec![wide_surf.clone()], 0)
        .unwrap();
    vm.call_builtin(
        "draw_sprite_stretched",
        &ctx,
        vec![
            Value::Int(px1_id),
            Value::Int(0),
            Value::Real(0.0),
            Value::Real(0.0),
            Value::Real(5000.0),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
        .unwrap();
    let wide = vm.world.surface(wide_surf.id()).unwrap();
    assert_eq!(wide.pixel(0, 0), [12, 34, 56, 255]);
    assert_eq!(wide.pixel(4095, 0), [12, 34, 56, 255]);
    assert_eq!(wide.pixel(4096, 0), [12, 34, 56, 255]);
    assert_eq!(wide.pixel(4999, 0), [12, 34, 56, 255]);

    // 10. Partially off-screen NineSlice preserves exact phase for Repeat (1) and Mirror (2)
    let mut pat = crate::graphics::Canvas::new(3, 1).unwrap();
    pat.plot(0, 0, [255, 0, 0, 255]);
    pat.plot(1, 0, [0, 255, 0, 255]);
    pat.plot(2, 0, [0, 0, 255, 255]);
    let pat_id = vm
        .world
        .assets
        .graphics
        .new_sprite(pat, [0.0, 0.0])
        .unwrap();
    for mode in [1_i32, 2_i32] {
        vm.world.assets.graphics.set_sprite_nineslice(
            pat_id,
            Some(crate::graphics::NineSlice {
                enabled: true,
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                tilemode: [0, 0, 0, 0, mode],
            }),
        );
        // Draw unclipped full 30px strip on a 30x1 reference surface at x=0.
        let ref_surf = vm
            .call_builtin(
                "surface_create",
                &ctx,
                vec![Value::Int(30), Value::Int(1)],
                0,
            )
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![ref_surf.clone()], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite_stretched",
            &ctx,
            vec![
                Value::Int(pat_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(30.0),
                Value::Real(1.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();

        // Draw the same 30px strip partially off-screen at x=-10 onto a 12x1 clipped surface.
        let clip_surf = vm
            .call_builtin(
                "surface_create",
                &ctx,
                vec![Value::Int(12), Value::Int(1)],
                0,
            )
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![clip_surf.clone()], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite_stretched",
            &ctx,
            vec![
                Value::Int(pat_id),
                Value::Int(0),
                Value::Real(-10.0),
                Value::Real(0.0),
                Value::Real(30.0),
                Value::Real(1.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();

        let ref_c = vm.world.surface(ref_surf.id()).unwrap();
        let clip_c = vm.world.surface(clip_surf.id()).unwrap();
        for x in 0..12 {
            assert_eq!(
                clip_c.pixel(x, 0),
                ref_c.pixel(x + 10, 0),
                "NineSlice mode={mode} off-screen phase mismatch at x={x}"
            );
        }
    }
}

#[test]
fn real_display_strips_trailing_zeros_like_gamemaker() {
    assert_eq!(Value::Real(1.5).to_string(), "1.5");
    assert_eq!(Value::Real(1.25).to_string(), "1.25");
    assert_eq!(Value::Real(1.567).to_string(), "1.57");
    assert_eq!(Value::Real(1.0).to_string(), "1");
    assert_eq!(Value::Real(-0.0).to_string(), "0");
}

#[test]
fn unknown_builtins_ignored_by_default_and_error_in_strict_mode() {
    let mut vm = test_vm();
    let ctx = crate::vm::Context::default();
    // Lenient default: unknown builtins do not crash and return sensible defaults.
    let r1 = vm
        .call_builtin("some_future_gm_is_ready", &ctx, vec![], 0)
        .unwrap();
    assert!(!r1.truth());
    let r2 = vm
        .call_builtin("some_future_gm_func", &ctx, vec![Value::Int(42)], 0)
        .unwrap();
    assert_eq!(r2.integer(), 0);
    assert!(
        vm.unknown_builtins_called()
            .contains(&"some_future_gm_func".to_string())
    );

    // Strict mode: returns unsupported built-in error.
    vm.set_strict_builtins(true);
    let err = vm
        .call_builtin("some_future_gm_func", &ctx, vec![], 0)
        .unwrap_err();
    assert!(err.to_string().contains("unsupported built-in"));
}

#[test]
fn sequences_3d_matrices_and_depth_buffer_work() {
    let mut vm = test_vm();
    let ctx = crate::vm::Context::default();

    // Sequence lifecycle
    let seq = vm.call_builtin("sequence_create", &ctx, vec![], 0).unwrap();
    assert!(
        vm.call_builtin("sequence_exists", &ctx, vec![seq.clone()], 0)
            .unwrap()
            .truth()
    );
    let layer = vm
        .call_builtin(
            "layer_create",
            &ctx,
            vec![Value::Int(0), Value::Text(Arc::from("seq_layer"))],
            0,
        )
        .unwrap();
    let elem = vm
        .call_builtin(
            "layer_sequence_create",
            &ctx,
            vec![layer, Value::Real(10.0), Value::Real(20.0), seq.clone()],
            0,
        )
        .unwrap();
    assert!(
        vm.call_builtin("layer_sequence_exists", &ctx, vec![elem.clone()], 0)
            .unwrap()
            .truth()
    );
    vm.call_builtin(
        "layer_sequence_x",
        &ctx,
        vec![elem.clone(), Value::Real(55.0)],
        0,
    )
    .unwrap();
    assert_eq!(
        vm.call_builtin("layer_sequence_get_x", &ctx, vec![elem.clone()], 0)
            .unwrap()
            .real(),
        55.0
    );
    vm.call_builtin("layer_sequence_pause", &ctx, vec![elem.clone()], 0)
        .unwrap();
    assert!(
        vm.call_builtin("layer_sequence_is_paused", &ctx, vec![elem.clone()], 0)
            .unwrap()
            .truth()
    );
    vm.call_builtin("layer_sequence_play", &ctx, vec![elem.clone()], 0)
        .unwrap();
    assert!(
        !vm.call_builtin("layer_sequence_is_paused", &ctx, vec![elem.clone()], 0)
            .unwrap()
            .truth()
    );
    vm.call_builtin("layer_sequence_destroy", &ctx, vec![elem.clone()], 0)
        .unwrap();
    assert!(
        !vm.call_builtin("layer_sequence_exists", &ctx, vec![elem], 0)
            .unwrap()
            .truth()
    );

    // 3D depth buffer occlusion test on a surface
    let surf = vm
        .call_builtin(
            "surface_create",
            &ctx,
            vec![Value::Int(16), Value::Int(16)],
            0,
        )
        .unwrap();
    vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
        .unwrap();
    vm.call_builtin("d3d_start", &ctx, vec![], 0).unwrap();
    // Draw near red triangle at z = 100
    vm.call_builtin("d3d_primitive_begin", &ctx, vec![Value::Int(4)], 0)
        .unwrap();
    vm.call_builtin(
        "d3d_vertex_color",
        &ctx,
        vec![
            Value::Real(0.0),
            Value::Real(0.0),
            Value::Real(100.0),
            Value::Int(0x0000ff),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "d3d_vertex_color",
        &ctx,
        vec![
            Value::Real(16.0),
            Value::Real(0.0),
            Value::Real(100.0),
            Value::Int(0x0000ff),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "d3d_vertex_color",
        &ctx,
        vec![
            Value::Real(0.0),
            Value::Real(16.0),
            Value::Real(100.0),
            Value::Int(0x0000ff),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin("d3d_primitive_end", &ctx, vec![], 0)
        .unwrap();
    // Draw far blue triangle at z = 500 (must be occluded by z-test!)
    vm.call_builtin("d3d_primitive_begin", &ctx, vec![Value::Int(4)], 0)
        .unwrap();
    vm.call_builtin(
        "d3d_vertex_color",
        &ctx,
        vec![
            Value::Real(0.0),
            Value::Real(0.0),
            Value::Real(500.0),
            Value::Int(0xff0000),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "d3d_vertex_color",
        &ctx,
        vec![
            Value::Real(16.0),
            Value::Real(0.0),
            Value::Real(500.0),
            Value::Int(0xff0000),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin(
        "d3d_vertex_color",
        &ctx,
        vec![
            Value::Real(0.0),
            Value::Real(16.0),
            Value::Real(500.0),
            Value::Int(0xff0000),
            Value::Real(1.0),
        ],
        0,
    )
    .unwrap();
    vm.call_builtin("d3d_primitive_end", &ctx, vec![], 0)
        .unwrap();
    vm.call_builtin("d3d_end", &ctx, vec![], 0).unwrap();
    vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
        .unwrap();

    let px = vm
        .call_builtin(
            "surface_getpixel",
            &ctx,
            vec![surf, Value::Int(2), Value::Int(2)],
            0,
        )
        .unwrap()
        .integer();
    assert_eq!(
        px & 0xff,
        255,
        "near red triangle must occlude far blue triangle via Z-buffer"
    );
    assert_eq!((px >> 16) & 0xff, 0);
}

#[test]
fn room_get_name_sentinel_returns_gpl_provenance_notice() {
    let notice = runtime_provenance_notice();
    assert!(notice.contains("Ihor Harayda"));
    assert!(notice.contains("GNU GPL-3.0"));
    assert!(notice.contains("github.com/IhorHarayda/gmvm-rs"));
}

#[test]
fn min_and_max_ignore_nan_arguments() {
    let mut vm = test_vm();
    let ctx = Context::default();
    let max_ab = vm
        .call_builtin(
            "max",
            &ctx,
            vec![Value::Real(0.1), Value::Real(f64::NAN)],
            0,
        )
        .unwrap()
        .real();
    assert!((max_ab - 0.1).abs() < 1e-12, "max(0.1, NaN) = {max_ab}");
    let max_ba = vm
        .call_builtin(
            "max",
            &ctx,
            vec![Value::Real(f64::NAN), Value::Real(0.1)],
            0,
        )
        .unwrap()
        .real();
    assert!((max_ba - 0.1).abs() < 1e-12, "max(NaN, 0.1) = {max_ba}");
    let min_ab = vm
        .call_builtin(
            "min",
            &ctx,
            vec![Value::Real(0.1), Value::Real(f64::NAN)],
            0,
        )
        .unwrap()
        .real();
    assert!((min_ab - 0.1).abs() < 1e-12, "min(0.1, NaN) = {min_ab}");
    let min_ba = vm
        .call_builtin(
            "min",
            &ctx,
            vec![Value::Real(f64::NAN), Value::Real(0.1)],
            0,
        )
        .unwrap()
        .real();
    assert!((min_ba - 0.1).abs() < 1e-12, "min(NaN, 0.1) = {min_ba}");
    let max_inf = vm
        .call_builtin(
            "max",
            &ctx,
            vec![Value::Real(0.1), Value::Real(f64::INFINITY)],
            0,
        )
        .unwrap()
        .real();
    assert!(max_inf.is_infinite() && max_inf.is_sign_positive());
}

#[test]
fn view_surface_id_builtin_array_and_nested_surface_projection() {
    let mut vm = test_vm();
    let ctx = Context::default();
    let surf = vm
        .call_builtin(
            "surface_create",
            &ctx,
            vec![Value::Int(640), Value::Int(480)],
            0,
        )
        .unwrap();
    let surf_id = surf.id();
    assert!(surf_id > 0);

    // Built-in view_surface_id array defaults to -1 and syncs with view_set/get_surface_id
    assert_eq!(vm.world.view_surface_id(1), -1);
    vm.call_builtin(
        "view_set_surface_id",
        &ctx,
        vec![Value::Int(1), surf.clone()],
        0,
    )
    .unwrap();
    assert_eq!(vm.world.view_surface_id(1), surf_id);
    let arr_val = vm
        .world
        .get_builtin_var("view_surface_id")
        .expect("view_surface_id builtin var");
    if let Value::Array(arr) = arr_val {
        assert_eq!(arr.borrow()[1].id(), surf_id);
        arr.borrow_mut()[2] = Value::Int(surf_id);
    } else {
        panic!("expected view_surface_id to be an array");
    }
    assert_eq!(
        vm.call_builtin("view_get_surface_id", &ctx, vec![Value::Int(2)], 0)
            .unwrap()
            .id(),
        surf_id
    );

    // Nested surface_set_target / surface_reset_target must restore prior projection
    assert!(vm.world.render.set_target(surf_id));
    let view_proj =
        crate::raster::Projection::view([120.0, 40.0, 640.0, 480.0], [0.0, 0.0, 640.0, 480.0], 0.0);
    vm.world
        .render
        .surface_mut(surf_id)
        .unwrap()
        .set_projection(view_proj, [0.0, 0.0, 640.0, 480.0]);
    let before = vm
        .world
        .render
        .surface(surf_id)
        .unwrap()
        .projection_forward();

    assert!(vm.world.render.set_target(surf_id));
    let inner = vm
        .world
        .render
        .surface(surf_id)
        .unwrap()
        .projection_forward();
    assert_ne!(
        before, inner,
        "nested set_target resets projection to identity"
    );

    assert!(vm.world.render.reset_target());
    let after = vm
        .world
        .render
        .surface(surf_id)
        .unwrap()
        .projection_forward();
    assert_eq!(
        before, after,
        "reset_target must restore outer view camera projection"
    );
    assert!(vm.world.render.reset_target());
}

#[test]
fn call_value_with_duped_callable_receiver_keeps_caller_self() {
    let mut vm = test_vm();
    let ctx = Context::default();
    let callable = Value::Builtin(Arc::from("abs"));
    // GML emits `Push arr[i]; Dup; CallValue` where receiver is a copy of the callable itself.
    let res = vm
        .call_value(callable.clone(), callable, &ctx, vec![Value::Int(-7)], 0)
        .expect("call_value with callable receiver must not resolve id() == 0 as object selector");
    assert_eq!(res.integer(), 7);

    let unbound = Value::Method(std::rc::Rc::new(crate::value::Method {
        target: crate::value::Callable::Builtin(Arc::from("abs")),
        receiver: Value::Undefined,
    }));
    let res2 = vm
        .call_value(unbound.clone(), unbound, &ctx, vec![Value::Int(-42)], 0)
        .expect("call_value with unbound method receiver must keep caller self");
    assert_eq!(res2.integer(), 42);
}
