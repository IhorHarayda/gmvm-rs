use super::assets::precompute_object_tables;
use super::*;
    #[test]
    fn undefined_and_bool_selectors_do_not_match_object_zero() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_zero", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let id0 = vm.spawn(10.0, 20.0, 0, None, 0).unwrap();
        let ctx = Context::default();

        assert_eq!(vm.select(&Value::Int(0), &ctx).len(), 1);
        assert!(vm.select(&Value::Undefined, &ctx).is_empty());
        assert!(vm.select(&Value::Bool(false), &ctx).is_empty());
        assert!(vm.resolve_receiver(&Value::Undefined, &ctx).is_err());
        assert!(vm.resolve_receiver(&Value::Bool(false), &ctx).is_err());

        assert!(
            !vm.call_builtin("instance_exists", &ctx, vec![Value::Undefined], 0)
                .unwrap()
                .truth()
        );
        assert!(
            !vm.call_builtin("instance_exists", &ctx, vec![Value::Bool(false)], 0)
                .unwrap()
                .truth()
        );
        assert!(
            vm.call_builtin("instance_exists", &ctx, vec![Value::Int(0)], 0)
                .unwrap()
                .truth()
        );
        assert_eq!(
            vm.call_builtin("instance_number", &ctx, vec![Value::Undefined], 0)
                .unwrap()
                .id(),
            0
        );
        vm.call_builtin("instance_destroy", &ctx, vec![Value::Undefined], 0)
            .unwrap();
        vm.call_builtin("instance_destroy", &ctx, vec![Value::Bool(false)], 0)
            .unwrap();
        assert!(vm.world.instances.contains_key(&id0));
        assert!(!vm.world.pending_destroy.contains(&id0));
    }

    use crate::room_layers::LayerSprite;

    fn empty_test_vm() -> Vm {
        Vm::new(Program {
            info: GameInfo {
                name: Arc::from("test"),
                display_name: Arc::from("test"),
                bytecode: 17,
                header_version: [2, 0, 0, 0],
                version: [2024, 0, 0, 0],
                width: 640,
                height: 480,
                last_instance: 100_000,
                room_order: vec![],
                fps: 30.0,
                game_id: 0,
            },
            strings: vec![],
            bodies: vec![],
            symbols: vec![],
            codes: vec![],
            chunks: std::collections::BTreeMap::new(),
            scripts: vec![],
            initializers: vec![],
            names: FxHashMap::default(),
        })
    }

    fn make_object(name: &str, step_code: Option<usize>) -> Object {
        let mut events = FxHashMap::default();
        if let Some(code) = step_code {
            events.insert((3, 0), vec![code]);
        }
        Object {
            name: Arc::from(name),
            sprite: -1,
            mask: -1,
            depth: 0,
            parent: -100,
            visible: true,
            solid: false,
            persistent: false,
            events,
            ancestors: Vec::new(),
            resolved_events: FxHashMap::default(),
            collision_targets: Vec::new(),
            has_draw_event: false,
        }
    }

    #[test]
    fn spriteless_distance_layers_and_shaders() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_a", None), make_object("obj_b", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.assets.shader_names.push(Arc::from("shd_shadowblend"));
        vm.world.ensure_count_tables();

        let id_a = vm.spawn(10.0, 20.0, 0, None, 0).unwrap();
        let _id_b = vm.spawn(13.0, 24.0, 1, None, 0).unwrap();
        let ctx = Context::instance(id_a);

        // Spriteless instances fall back to (x, y) for distance_to_point / distance_to_object.
        let d_pt = vm
            .call_builtin(
                "distance_to_point",
                &ctx,
                vec![Value::Real(13.0), Value::Real(24.0)],
                0,
            )
            .unwrap()
            .real();
        assert!((d_pt - 5.0).abs() < 1e-9, "d_pt={d_pt}");
        let d_obj = vm
            .call_builtin("distance_to_object", &ctx, vec![Value::Int(1)], 0)
            .unwrap()
            .real();
        assert!((d_obj - 5.0).abs() < 1e-9, "d_obj={d_obj}");

        // layer_element_move transfers a LayerSprite onto an Instances layer via extra_sprites.
        let elem_id = ELEMENT_ID_BASE + 1;
        let mut assets_layer = Layer::empty(10, Arc::from("Assets"), 100);
        assets_layer.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: elem_id,
                name: Arc::from("spr_elem"),
                sprite: 0,
                position: [42.0, 84.0],
                scale: [1.0, 1.0],
                tint: 0xff_ff_ff_ff,
                speed: 1.0,
                per_step: false,
                frame: 0.0,
                angle: 0.0,
            }],
        };
        let mut inst_layer = Layer::empty(20, Arc::from("Instances"), -50);
        inst_layer.data = LayerData::Instances(vec![id_a]);
        vm.world.layers = vec![assets_layer, inst_layer];

        vm.call_builtin(
            "layer_element_move",
            &ctx,
            vec![Value::Int(elem_id), Value::Int(20)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("layer_get_element_layer", &ctx, vec![Value::Int(elem_id)], 0)
                .unwrap()
                .id(),
            20
        );
        assert_eq!(
            vm.call_builtin("layer_get_element_type", &ctx, vec![Value::Int(elem_id)], 0)
                .unwrap()
                .id(),
            4
        );
        assert_eq!(
            vm.call_builtin("layer_sprite_get_x", &ctx, vec![Value::Int(elem_id)], 0)
                .unwrap()
                .real(),
            42.0
        );
        let elems = vm
            .call_builtin("layer_get_all_elements", &ctx, vec![Value::Int(20)], 0)
            .unwrap();
        if let Value::Array(items) = elems {
            let ids: Vec<i32> = items.borrow().iter().map(Value::id).collect();
            assert!(ids.contains(&id_a) && ids.contains(&elem_id));
        } else {
            panic!("expected array from layer_get_all_elements");
        }

        // layer_script_begin / layer_script_end round-trip.
        vm.call_builtin(
            "layer_script_begin",
            &ctx,
            vec![Value::Int(20), Value::Int(10001)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "layer_script_end",
            &ctx,
            vec![Value::Int(20), Value::Int(10002)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("layer_get_script_begin", &ctx, vec![Value::Int(20)], 0)
                .unwrap()
                .id(),
            10001
        );
        assert_eq!(
            vm.call_builtin("layer_get_script_end", &ctx, vec![Value::Int(20)], 0)
                .unwrap()
                .id(),
            10002
        );

        // Shader support flags and integer uniform setter.
        assert!(vm
            .call_builtin("shaders_are_supported", &ctx, vec![], 0)
            .unwrap()
            .truth());
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(99)], 0)
            .unwrap()
            .truth());
        let u = vm
            .call_builtin(
                "shader_get_uniform",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_flag"))],
                0,
            )
            .unwrap();
        vm.call_builtin("shader_set_uniform_i", &ctx, vec![u, Value::Int(3)], 0)
            .unwrap();
        assert_eq!(vm.world.render.uniform_f(0, "u_flag"), Some(&[3.0][..]));
    }

    #[test]
    fn broadcast_dispatches_in_object_index_order_and_tracks_lifecycle() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![
            make_object("obj_early", Some(0)),
            make_object("obj_late", Some(0)),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Spawn obj_late (1) before obj_early (0), mirroring a cutscene controller spawning a readable.
        let late_id = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        let early_id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        assert_eq!(
            vm.collect_broadcast_targets(3, 0, false),
            vec![early_id, late_id]
        );

        // Deactivation hides from broadcast; reactivation restores in object order.
        vm.world.deactivate_instance(early_id);
        assert_eq!(vm.collect_broadcast_targets(3, 0, false), vec![late_id]);
        vm.world.activate_instance(early_id);
        assert_eq!(
            vm.collect_broadcast_targets(3, 0, false),
            vec![early_id, late_id]
        );

        // instance_change moves the instance between object buckets.
        vm.world.change_instance_object(late_id, 0);
        assert_eq!(
            vm.collect_broadcast_targets(3, 0, false),
            vec![early_id, late_id]
        );

        // Destruction removes it from object buckets on cleanup.
        vm.destroy_instance(early_id, false, 0).unwrap();
        vm.world.remove_destroyed();
        assert_eq!(vm.collect_broadcast_targets(3, 0, false), vec![late_id]);
    }

    #[test]
    fn process_alarms_dispatches_by_alarm_index_then_object_index_order() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.symbols = vec![Symbol {
            name: Arc::from("last_alarm"),
            scope: Some(-5),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        }];
        let make_set_global = |val: i16| {
            vec![
                Instruction {
                    address: 0,
                    opcode: Opcode::PushShort,
                    first: Type::Short,
                    second: Type::Real,
                    immediate: val,
                    extra: 0,
                    comparison: 0,
                    operand: 0,
                    target: None,
                    symbol: None,
                    local_slot: u16::MAX,
                },
                Instruction {
                    address: 0,
                    opcode: Opcode::Store,
                    first: Type::Variable,
                    second: Type::Int,
                    immediate: -5,
                    extra: 0,
                    comparison: 0,
                    operand: 0xa000_0000,
                    target: None,
                    symbol: Some(0),
                    local_slot: u16::MAX,
                },
            ]
        };
        let make_code = |name: &str, body_idx: usize| Code {
            name: Arc::from(name),
            body: body_idx,
            offset: 0,
            byte_len: 0,
            entry: 0,
            locals: 0,
            arguments: 0,
            fast_locals: 0,
        };
        vm.program.bodies = vec![
            Body {
                instructions: make_set_global(1),
            },
            Body {
                instructions: make_set_global(2),
            },
        ];
        vm.program.codes = vec![make_code("alarm_early", 0), make_code("alarm_late", 1)];

        let mut obj_early = make_object("obj_early", None);
        obj_early.events.insert((2, 0), vec![0]);
        let mut obj_late = make_object("obj_late", None);
        obj_late.events.insert((2, 0), vec![1]);
        vm.world.assets.objects = vec![obj_early, obj_late];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Spawn obj_late (1) BEFORE obj_early (0), mirroring obj_choicer_neo vs newly created obj_dialoguer.
        let late_id = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        let early_id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world.instances.get_mut(&late_id).unwrap().alarm[0] = 1;
        vm.world.instances.get_mut(&early_id).unwrap().alarm[0] = 1;

        vm.reset_budget();
        vm.process_alarms().unwrap();
        assert_eq!(
            vm.globals.get("last_alarm").map(Value::id),
            Some(2),
            "Alarm_0 must dispatch in object-index order (obj_early before obj_late)"
        );
    }

    #[test]
    fn room_goto_skips_remaining_frame_events_before_transition() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str, scope: Option<i32>, target: CallTarget| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: target,
        };
        // Symbols: 0=interact, 1=after_goto, 2=room_end_ran, 3=room_start_ran, 4=room_goto
        vm.program.symbols = vec![
            sym("interact", Some(-5), CallTarget::Builtin),
            sym("after_goto", Some(-5), CallTarget::Builtin),
            sym("room_end_ran", Some(-5), CallTarget::Builtin),
            sym("room_start_ran", Some(-5), CallTarget::Builtin),
            sym("room_goto", None, CallTarget::Builtin),
        ];
        let push_short = |val: i16| Instruction {
            address: 0,
            opcode: Opcode::PushShort,
            first: Type::Short,
            second: Type::Real,
            immediate: val,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: None,
            local_slot: u16::MAX,
        };
        let store_global = |sym_idx: usize| Instruction {
            address: 0,
            opcode: Opcode::Store,
            first: Type::Variable,
            second: Type::Int,
            immediate: -5,
            extra: 0,
            comparison: 0,
            operand: 0xa000_0000,
            target: None,
            symbol: Some(sym_idx),
            local_slot: u16::MAX,
        };
        let call_builtin = |sym_idx: usize, argc: i16| Instruction {
            address: 0,
            opcode: Opcode::Call,
            first: Type::Int,
            second: Type::Real,
            immediate: argc,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: Some(sym_idx),
            local_slot: u16::MAX,
        };
        let discard = Instruction {
            address: 0,
            opcode: Opcode::Discard,
            first: Type::Variable,
            second: Type::Real,
            immediate: 0,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: None,
            local_slot: u16::MAX,
        };
        let conv_var = Instruction {
            address: 0,
            opcode: Opcode::Conv,
            first: Type::Int,
            second: Type::Variable,
            immediate: 0,
            extra: 0,
            comparison: 0,
            operand: 0,
            target: None,
            symbol: None,
            local_slot: u16::MAX,
        };
        let add_code = |vm: &mut Vm, name: &str, instructions: Vec<Instruction>| -> usize {
            let body_idx = vm.program.bodies.len();
            vm.program.bodies.push(Body { instructions });
            let code_idx = vm.program.codes.len();
            vm.program.codes.push(Code {
                name: Arc::from(name),
                locals: 0,
                arguments: 0,
                offset: 0,
                byte_len: 0,
                body: body_idx,
                entry: 0,
                fast_locals: 0,
            });
            code_idx
        };

        // Code 0 (Alarm 0): global.interact = 3; room_goto(1); global.after_goto = 1;
        let alarm_code = add_code(
            &mut vm,
            "alarm_goto",
            vec![
                push_short(3),
                store_global(0),
                push_short(1),
                conv_var,
                call_builtin(4, 1),
                discard,
                push_short(1),
                store_global(1),
            ],
        );
        // Code 1 (End Step / Step 2): global.interact = 1; (must NOT run after Alarm 0 called room_goto!)
        let end_step_code = add_code(&mut vm, "end_step_lock", vec![push_short(1), store_global(0)]);
        // Code 2 (Room End): global.room_end_ran = 1;
        let room_end_code = add_code(&mut vm, "room_end", vec![push_short(1), store_global(2)]);
        // Code 3 (Room Start): global.room_start_ran = 1;
        let room_start_code = add_code(&mut vm, "room_start", vec![push_short(1), store_global(3)]);

        let mut delayer = make_object("obj_script_delayed", None);
        delayer.events.insert((2, 0), vec![alarm_code]);
        let mut controller = make_object("obj_church_ctrl", None);
        controller.events.insert((3, 2), vec![end_step_code]);
        controller.events.insert((7, 5), vec![room_end_code]);
        let mut target_obj = make_object("obj_target", None);
        target_obj.events.insert((7, 4), vec![room_start_code]);

        vm.world.assets.objects = vec![delayer, controller, target_obj];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let make_room = |name: &str, placements: Vec<Placement>| Room {
            name: Arc::from(name),
            width: 640,
            height: 480,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements,
            layers: Vec::new(),
            views_enabled: false,
            views: Vec::new(),
        };
        let place = |obj: i32, id: i32| Placement {
            obj,
            id,
            position: [0.0, 0.0],
            scale: [1.0, 1.0],
            rotation: 0.0,
            color: 0xff_ff_ff_ff,
            image_index: 0.0,
            image_speed: 1.0,
            pre_create: None,
            creation: None,
            depth: None,
            layer: None,
        };
        vm.world.assets.rooms = vec![
            make_room("rm_start", vec![place(0, 100_001), place(1, 100_002)]),
            make_room("rm_dest", vec![place(2, 100_003)]),
        ];
        vm.program.info.room_order = vec![0, 1];
        vm.start_game().unwrap();
        vm.world
            .instances
            .get_mut(&100_001)
            .unwrap()
            .set_alarm(0, 1);

        vm.tick().unwrap();

        assert_eq!(vm.world.room, 1, "room_goto should transition at end of tick");
        assert_eq!(
            vm.globals.get("after_goto").map(Value::id),
            Some(1),
            "code after room_goto in the same event must still run"
        );
        assert_eq!(
            vm.globals.get("interact").map(Value::id),
            Some(3),
            "End Step of old room must NOT run after Alarm 0 requested room_goto"
        );
        assert_eq!(vm.globals.get("room_end_ran").map(Value::id), Some(1));
        assert_eq!(vm.globals.get("room_start_ran").map(Value::id), Some(1));
    }

    #[test]
    fn shader_is_compiled_matches_prepared_shader_support_before_shader_set() {
        let mut vm = empty_test_vm();
        vm.world.assets.shader_names = vec![
            Arc::from("shd_invert"),
            Arc::from("shd_unimplemented_custom"),
            Arc::from("shd_default"),
        ];
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };

        // Check shader_exists and shader_is_compiled BEFORE any shader_set call.
        assert!(vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());

        // Unimplemented resource exists in SHDR but is NOT compiled.
        assert!(vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(1)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(1)], 0)
            .unwrap()
            .truth());

        // Pass-through default shader is supported.
        assert!(vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(2)], 0)
            .unwrap()
            .truth());
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(2)], 0)
            .unwrap()
            .truth());

        // Out-of-bounds and negative IDs neither exist nor compile.
        assert!(!vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(-1)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(-1)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_exists", &ctx, vec![Value::Int(99)], 0)
            .unwrap()
            .truth());
        assert!(!vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(99)], 0)
            .unwrap()
            .truth());

        // Pixel test with shd_invert after shader_set.
        let mut spr_canvas = Canvas::new(1, 1).unwrap();
        spr_canvas.plot(0, 0, [10, 40, 200, 255]);
        let spr_id = vm
            .world
            .assets
            .graphics
            .new_sprite(spr_canvas, [0.0, 0.0])
            .unwrap();
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(1), Value::Int(1)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
            .unwrap();
        vm.call_builtin("shader_set", &ctx, vec![Value::Int(0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![
                Value::Int(spr_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("shader_reset", &ctx, vec![], 0).unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(0, 0),
            [245, 215, 55, 255]
        );
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn auto_transpiled_unknown_glsl_shader_renders_on_gpu() {
        let mut vm = empty_test_vm();
        let vs = r#"
            attribute vec3 in_Position;
            attribute vec4 in_Colour;
            attribute vec2 in_TextureCoord;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                gl_Position = gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * vec4(in_Position, 1.0);
                v_vColour = in_Colour;
                v_vTexcoord = in_TextureCoord;
            }
        "#;
        let fs = r#"
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            uniform vec3 u_tint;
            uniform float u_mix;
            uniform sampler2D u_mask;
            void main() {
                vec4 base = texture2D(gm_BaseTexture, v_vTexcoord) * v_vColour;
                float m = texture2D(u_mask, v_vTexcoord).r;
                base.rgb = mix(base.rgb, u_tint, u_mix * m);
                gl_FragColor = base;
            }
        "#;
        vm.world.assets.shader_names = vec![Arc::from("shd_chapter7_custom_fx")];
        vm.world.assets.shader_sources = vec![crate::shader_transpiler::RawShaderSource {
            name: "shd_chapter7_custom_fx".into(),
            kind: 1,
            glsl_es_vertex: vs.into(),
            glsl_es_fragment: fs.into(),
            ..Default::default()
        }];

        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };

        // Unknown shader name with valid GLSL ES source must report compiled = true.
        assert!(vm
            .call_builtin("shader_is_compiled", &ctx, vec![Value::Int(0)], 0)
            .unwrap()
            .truth());

        // Create a 4x4 sprite (solid [40, 80, 200, 255]) and a 4x4 mask surface (solid R=255).
        let mut spr_canvas = Canvas::new(4, 4).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                spr_canvas.plot(x, y, [40, 80, 200, 255]);
            }
        }
        let spr_id = vm
            .world
            .assets
            .graphics
            .new_sprite(spr_canvas, [0.0, 0.0])
            .unwrap();
        let mask_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0)
            .unwrap();
        vm.world
            .surface_mut(mask_surf.id())
            .unwrap()
            .clear(Color(0x0000_00ff), 1.0); // R=255, G=0, B=0, A=255

        let dst_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0)
            .unwrap();

        let u_tint = vm
            .call_builtin(
                "shader_get_uniform",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_tint"))],
                0,
            )
            .unwrap();
        let u_mix = vm
            .call_builtin(
                "shader_get_uniform",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_mix"))],
                0,
            )
            .unwrap();
        let u_mask = vm
            .call_builtin(
                "shader_get_sampler_index",
                &ctx,
                vec![Value::Int(0), Value::Text(Arc::from("u_mask"))],
                0,
            )
            .unwrap();
        let mask_tex = vm
            .call_builtin("surface_get_texture", &ctx, vec![mask_surf], 0)
            .unwrap();

        vm.call_builtin("surface_set_target", &ctx, vec![dst_surf.clone()], 0)
            .unwrap();
        vm.call_builtin("shader_set", &ctx, vec![Value::Int(0)], 0)
            .unwrap();
        vm.call_builtin(
            "shader_set_uniform_f",
            &ctx,
            vec![u_tint, Value::Real(1.0), Value::Real(0.0), Value::Real(0.0)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "shader_set_uniform_f",
            &ctx,
            vec![u_mix, Value::Real(0.5)],
            0,
        )
        .unwrap();
        vm.call_builtin("texture_set_stage", &ctx, vec![u_mask, mask_tex], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![
                Value::Int(spr_id),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("shader_reset", &ctx, vec![], 0).unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();

        // Expected: mix([40, 80, 200], [255, 0, 0], 0.5 * 1.0) = [148, 40, 100, 255]
        let px = vm.world.surface(dst_surf.id()).unwrap().pixel(2, 2);
        assert!(
            (px[0] as i32 - 148).abs() <= 2
                && (px[1] as i32 - 40).abs() <= 2
                && (px[2] as i32 - 100).abs() <= 2
                && px[3] == 255,
            "unexpected GPU-shaded pixel: {px:?}"
        );
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn gpu_transpiled_shd_hue_matches_cpu_reference() {
        let vs = r#"
            attribute vec3 in_Position;
            attribute vec4 in_Colour;
            attribute vec2 in_TextureCoord;
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            void main() {
                gl_Position = gm_Matrices[MATRIX_WORLD_VIEW_PROJECTION] * vec4(in_Position, 1.0);
                v_vColour = in_Colour;
                v_vTexcoord = in_TextureCoord;
            }
        "#;
        let fs = r#"
            varying vec2 v_vTexcoord;
            varying vec4 v_vColour;
            uniform float u_Position;
            const mat3 rgb2yiq = mat3(0.299, 0.587, 0.114, 0.595716, -0.274453, -0.321263, 0.211456, -0.522591, 0.311135);
            const mat3 yiq2rgb = mat3(1.0, 0.9563, 0.6210, 1.0, -0.2721, -0.6474, 1.0, -1.1070, 1.7046);
            void main() {
                vec4 tColor = texture2D(gm_BaseTexture, v_vTexcoord);
                vec3 yColor = (tColor.rgb * v_vColour.rgb) * rgb2yiq;
                float originalHue = atan(yColor.b, yColor.g);
                float finalHue = originalHue + u_Position;
                float chroma = sqrt(yColor.b * yColor.b + yColor.g * yColor.g);
                vec3 yFinalColor = vec3(yColor.r, chroma * cos(finalHue), chroma * sin(finalHue));
                gl_FragColor = vec4(yFinalColor * yiq2rgb, tColor.a * v_vColour.a);
            }
        "#;

        let run_case = |force_gpu: bool| -> [u8; 4] {
            let mut vm = empty_test_vm();
            vm.world.assets.shader_names = vec![Arc::from("shd_hue")];
            vm.world.assets.shader_sources = vec![crate::shader_transpiler::RawShaderSource {
                name: "shd_hue".into(),
                kind: 1,
                glsl_es_vertex: vs.into(),
                glsl_es_fragment: fs.into(),
                ..Default::default()
            }];
            vm.set_force_gpu_shaders(force_gpu);
            let ctx = Context {
                this: crate::vm::Receiver::Global,
                other: crate::vm::Receiver::Global,
                event: None,
            };
            let mut spr = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    spr.plot(x, y, [210, 90, 45, 255]);
                }
            }
            let spr_id = vm.world.assets.graphics.new_sprite(spr, [0.0, 0.0]).unwrap();
            let surf = vm
                .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(4)], 0)
                .unwrap();
            let u_pos = vm
                .call_builtin(
                    "shader_get_uniform",
                    &ctx,
                    vec![Value::Int(0), Value::Text(Arc::from("u_Position"))],
                    0,
                )
                .unwrap();
            vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
                .unwrap();
            vm.call_builtin("shader_set", &ctx, vec![Value::Int(0)], 0)
                .unwrap();
            vm.call_builtin("shader_set_uniform_f", &ctx, vec![u_pos, Value::Real(1.25)], 0)
                .unwrap();
            vm.call_builtin(
                "draw_sprite",
                &ctx,
                vec![Value::Int(spr_id), Value::Int(0), Value::Real(0.0), Value::Real(0.0)],
                0,
            )
            .unwrap();
            vm.call_builtin("shader_reset", &ctx, vec![], 0).unwrap();
            vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
                .unwrap();
            vm.world.surface(surf.id()).unwrap().pixel(2, 2)
        };

        let cpu_px = run_case(false);
        let gpu_px = run_case(true);
        for c in 0..4 {
            assert!(
                (cpu_px[c] as i32 - gpu_px[c] as i32).abs() <= 2,
                "CPU {cpu_px:?} vs GPU {gpu_px:?} mismatch on channel {c}"
            );
        }
    }

    #[test]
    fn gamepad_vibration_and_led_feedback_round_trip() {
        let mut vm = empty_test_vm();
        vm.enable_gamepads();
        vm.update_gamepad(0, "TestPad", [0.0; 16], [0.0; 4]);
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        vm.call_builtin(
            "gamepad_set_vibration",
            &ctx,
            vec![Value::Int(0), Value::Real(0.75), Value::Real(0.25)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "gamepad_set_color",
            &ctx,
            vec![Value::Int(0), Value::Int(0x0033_2211)],
            0,
        )
        .unwrap();
        assert_eq!(vm.gamepad_vibration(0), (0.75, 0.25));
        assert_eq!(
            vm.take_gamepad_feedback(0),
            (Some((0.75, 0.25)), Some([0x11, 0x22, 0x33]))
        );
        // Dirty flags cleared after reading.
        assert_eq!(vm.take_gamepad_feedback(0), (None, None));
        vm.stop_gamepad_vibration();
        assert_eq!(vm.gamepad_vibration(0), (0.0, 0.0));
        assert_eq!(vm.take_gamepad_feedback(0), (Some((0.0, 0.0)), None));
    }

    #[test]
    fn audio_bus_and_dsp_effects_process_audio() {
        let mut vm = empty_test_vm();
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let bus = vm.call_builtin("audio_bus_create", &ctx, vec![], 0).unwrap();
        let mut params = crate::value::FxHashMap::default();
        params.insert(Arc::from("gain"), Value::Real(0.25));
        let ef_gain = vm
            .call_builtin(
                "audio_effect_create",
                &ctx,
                vec![Value::Int(2), Value::object(params)],
                0,
            )
            .unwrap();
        if let Value::Struct(bs) = &bus {
            if let Some(Value::Array(effs)) = bs.borrow().get("effects").cloned() {
                effs.borrow_mut()[0] = ef_gain;
            }
        }
        let em = vm
            .call_builtin("audio_emitter_create", &ctx, vec![], 0)
            .unwrap();
        vm.call_builtin("audio_emitter_bus", &ctx, vec![em.clone(), bus.clone()], 0)
            .unwrap();
        let assigned = vm
            .call_builtin("audio_emitter_get_bus", &ctx, vec![em.clone()], 0)
            .unwrap();
        assert_eq!(World::audio_bus_id(&assigned), World::audio_bus_id(&bus));
        let emitters = vm
            .call_builtin("audio_bus_get_emitters", &ctx, vec![bus.clone()], 0)
            .unwrap();
        if let Value::Array(arr) = emitters {
            assert_eq!(arr.borrow().len(), 1);
            assert_eq!(arr.borrow()[0].id(), em.id());
        } else {
            panic!("expected array");
        }

        // Verify DSP Gain/LPF2 processing directly on Mixer output via audio_bus_main.
        let main_bus = vm.world.get_builtin_var("audio_bus_main").unwrap();
        assert_eq!(World::audio_bus_id(&main_bus), 0);
        let ef_lpf = vm
            .call_builtin("audio_effect_create", &ctx, vec![Value::Int(4)], 0)
            .unwrap();
        if let Value::Struct(ms) = &main_bus {
            ms.borrow_mut().insert(Arc::from("gain"), Value::Real(0.5));
            if let Some(Value::Array(effs)) = ms.borrow().get("effects").cloned() {
                effs.borrow_mut()[0] = ef_lpf;
            }
        }
        vm.world.sync_audio_buses();

        // Clear bus emitters moves emitter back to main bus (0).
        vm.call_builtin("audio_bus_clear_emitters", &ctx, vec![bus], 0)
            .unwrap();
        assert_eq!(vm.world.audio.emitter_get_bus(em.id()), 0);
    }

    #[test]
    fn delta_time_reflects_explicit_intervals_and_fixed_headless_fallback() {
        let mut vm = empty_test_vm();
        vm.world.fps = 30.0;
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let read_dt = |vm: &Vm| {
            vm.world
                .get_builtin_field(crate::program::BuiltinVar::DeltaTime, &ctx, &vm.program.info)
                .unwrap()
                .real()
        };

        // Fixed headless default at 30 FPS (~33.333 ms).
        let nominal = 1_000_000.0 / 30.0;
        assert!((read_dt(&vm) - nominal).abs() < 1e-6);

        // Simulated 100 ms pause passed from monotonic clock.
        vm.set_delta_time_us(100_000.0);
        assert!((read_dt(&vm) - 100_000.0).abs() < 1e-6);

        // Simulated 60 Hz frame interval (16.6665 ms).
        vm.set_delta_time_us(16_666.5);
        assert!((read_dt(&vm) - 16_666.5).abs() < 1e-6);

        // Reset restores fixed deterministic headless step.
        vm.reset_delta_time();
        assert!((read_dt(&vm) - nominal).abs() < 1e-6);
    }

    #[test]
    fn numeric_string_relational_compare_does_not_crash() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.strings = vec![Arc::from("5")];
        let sym = |name: &str| Symbol {
            name: Arc::from(name),
            scope: Some(-5),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![sym("gt"), sym("ge_false"), sym("ge_true"), sym("eq")];
        let ins = |opcode, first, second, immediate, comparison, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_s5 = || ins(Opcode::Push, Type::String, Type::Real, 0, 0, 0, None);
        let conv = |from, to| ins(Opcode::Conv, from, to, 0, 0, 0, None);
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, 0, None);
        let cmp = |kind: u8| {
            ins(
                Opcode::Compare,
                Type::Variable,
                Type::Variable,
                0,
                kind,
                0,
                None,
            )
        };
        let store_g = |sym_idx: usize| {
            ins(
                Opcode::Store,
                Type::Variable,
                Type::Bool,
                -5,
                0,
                0xa000_0000,
                Some(sym_idx),
            )
        };

        // gt = ("5" > 0), ge_false = (4 >= "5"), ge_true = (5 >= "5"), eq = ("5" == 5)
        vm.program.bodies.push(Body {
            instructions: vec![
                push_s5(),
                conv(Type::String, Type::Variable),
                push_i(0),
                conv(Type::Int, Type::Variable),
                cmp(6),
                store_g(0),
                push_i(4),
                conv(Type::Int, Type::Variable),
                push_s5(),
                conv(Type::String, Type::Variable),
                cmp(5),
                store_g(1),
                push_i(5),
                conv(Type::Int, Type::Variable),
                push_s5(),
                conv(Type::String, Type::Variable),
                cmp(5),
                store_g(2),
                push_s5(),
                conv(Type::String, Type::Variable),
                push_i(5),
                conv(Type::Int, Type::Variable),
                cmp(3),
                store_g(3),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("cmp_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        vm.execute(0, vec![]).unwrap();
        assert!(vm.globals.get("gt").unwrap().truth());
        assert!(!vm.globals.get("ge_false").unwrap().truth());
        assert!(vm.globals.get("ge_true").unwrap().truth());
        assert!(vm.globals.get("eq").unwrap().truth());
    }

    #[test]
    fn preserve_display_room_still_draws_solid_color_background_layer() {
        let mut vm = empty_test_vm();
        let mut bg_layer = Layer::empty(10, Arc::from("BGCOLOR"), 1000);
        bg_layer.data = LayerData::Background(crate::room_layers::Backdrop {
            element_id: ELEMENT_ID_BASE + 1,
            asset: -1,
            legacy: false,
            visible: true,
            tiled: [false, false],
            stretch: false,
            scale: [1.0, 1.0],
            tint: 0xff00_0000, // opaque black solid-color background
            frame: 0.0,
            speed: 0.0,
            per_step: false,
        });
        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_dark"),
            width: 32,
            height: 32,
            speed: 30,
            color: Color::BLACK,
            clear: false,
            preserve_display: true,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: vec![bg_layer],
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.program.info.width = 32;
        vm.program.info.height = 32;
        vm.start_game().unwrap();
        vm.tick().unwrap();

        // Paint a bright ghost pixel on the application surface and verify next tick's BGCOLOR layer clears it.
        vm.world
            .canvas
            .as_mut()
            .unwrap()
            .plot(10, 10, [255, 0, 255, 255]);
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(10, 10),
            [255, 0, 255, 255]
        );
        vm.tick().unwrap();
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(10, 10),
            [0, 0, 0, 255],
            "solid-color BGCOLOR layer must overwrite previous frame pixels even when preserve_display=true"
        );
    }

    #[test]
    fn draw_tile_respects_draw_set_alpha_and_color() {
        let mut vm = empty_test_vm();
        let mut tileset_img = Canvas::new(4, 2).unwrap();
        for y in 0..2 {
            for x in 2..4 {
                tileset_img.plot(x, y, [255, 255, 255, 255]);
            }
        }
        let tileset = vm
            .world
            .assets
            .graphics
            .add_test_tileset(tileset_img, [2, 2], 2, vec![0, 1]);
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(4), Value::Int(2)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
            .unwrap();
        vm.call_builtin("draw_clear_alpha", &ctx, vec![Value::Int(0), Value::Real(1.0)], 0)
            .unwrap();

        // alpha = 0 must leave destination untouched.
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_tile",
            &ctx,
            vec![
                Value::Int(tileset),
                Value::Int(1),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(0, 0),
            [0, 0, 0, 255]
        );

        // alpha = 0.5 with white blends halfway over black.
        vm.call_builtin("draw_set_color", &ctx, vec![Value::Int(0x00ff_ffff)], 0)
            .unwrap();
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.5)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_tile",
            &ctx,
            vec![
                Value::Int(tileset),
                Value::Int(1),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        let half = vm.world.surface(surf.id()).unwrap().pixel(0, 0);
        assert!(
            (126..=129).contains(&half[0])
                && (126..=129).contains(&half[1])
                && (126..=129).contains(&half[2]),
            "expected ~50% blended white tile, got {half:?}"
        );

        // alpha = 1.0 with BGR blue tint draws pure blue.
        vm.call_builtin("draw_set_color", &ctx, vec![Value::Int(0x00ff_0000)], 0)
            .unwrap();
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(1.0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_tile",
            &ctx,
            vec![
                Value::Int(tileset),
                Value::Int(1),
                Value::Int(0),
                Value::Real(2.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(2, 0),
            [0, 0, 255, 255]
        );
    }

    #[test]
    fn undefined_relational_compare_returns_false_without_error() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str| Symbol {
            name: Arc::from(name),
            scope: Some(-5),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("undef"),
            sym("lt"),
            sym("le"),
            sym("eq"),
            sym("ne"),
            sym("ge"),
            sym("gt"),
            sym("zero_gt_undef"),
            sym("undef_le_undef"),
            sym("undef_ge_undef"),
        ];
        let ins = |opcode, first, second, immediate, comparison, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_undef = || {
            ins(
                Opcode::PushGlobal,
                Type::Variable,
                Type::Real,
                -5,
                0,
                0xa000_0000,
                Some(0),
            )
        };
        let push_zero = || ins(Opcode::PushShort, Type::Short, Type::Real, 0, 0, 0, None);
        let conv = |from, to| ins(Opcode::Conv, from, to, 0, 0, 0, None);
        let cmp = |kind: u8| {
            ins(
                Opcode::Compare,
                Type::Variable,
                Type::Variable,
                0,
                kind,
                0,
                None,
            )
        };
        let store_g = |sym_idx: usize| {
            ins(
                Opcode::Store,
                Type::Variable,
                Type::Bool,
                -5,
                0,
                0xa000_0000,
                Some(sym_idx),
            )
        };

        let mut instructions = Vec::new();
        for (idx, kind) in [(1usize, 1u8), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)] {
            instructions.push(push_undef());
            instructions.push(push_zero());
            instructions.push(conv(Type::Int, Type::Variable));
            instructions.push(cmp(kind));
            instructions.push(store_g(idx));
        }
        // 0 > undefined -> false
        instructions.push(push_zero());
        instructions.push(conv(Type::Int, Type::Variable));
        instructions.push(push_undef());
        instructions.push(cmp(6));
        instructions.push(store_g(7));
        // undefined <= undefined -> true, undefined >= undefined -> true
        instructions.push(push_undef());
        instructions.push(push_undef());
        instructions.push(cmp(2));
        instructions.push(store_g(8));
        instructions.push(push_undef());
        instructions.push(push_undef());
        instructions.push(cmp(5));
        instructions.push(store_g(9));

        vm.program.bodies.push(Body { instructions });
        vm.program.codes.push(Code {
            name: Arc::from("undef_cmp_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        vm.globals.insert(Arc::from("undef"), Value::Undefined);
        vm.execute(0, vec![]).unwrap();

        assert!(!vm.globals.get("lt").unwrap().truth());
        assert!(!vm.globals.get("le").unwrap().truth());
        assert!(!vm.globals.get("eq").unwrap().truth());
        assert!(vm.globals.get("ne").unwrap().truth());
        assert!(!vm.globals.get("ge").unwrap().truth());
        assert!(!vm.globals.get("gt").unwrap().truth());
        assert!(!vm.globals.get("zero_gt_undef").unwrap().truth());
        assert!(vm.globals.get("undef_le_undef").unwrap().truth());
        assert!(vm.globals.get("undef_ge_undef").unwrap().truth());
    }

    #[test]
    fn equal_depth_instances_draw_newer_behind_older_in_gms2() {
        let mut vm = empty_test_vm();
        vm.program.info.version = [2022, 8, 0, 0];
        vm.program.info.width = 8;
        vm.program.info.height = 4;

        let make_spr = |vm: &mut Vm, rgba: [u8; 4]| {
            let mut c = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    c.plot(x, y, rgba);
                }
            }
            vm.world.assets.graphics.new_sprite(c, [0.0, 0.0]).unwrap()
        };
        let spr_green = make_spr(&mut vm, [0, 255, 0, 255]);
        let spr_red = make_spr(&mut vm, [255, 0, 0, 255]);
        let spr_blue = make_spr(&mut vm, [0, 0, 255, 255]);
        let spr_yellow = make_spr(&mut vm, [255, 255, 0, 255]);

        let make_spr_obj = |name: &str, sprite: i32| {
            let mut obj = make_object(name, None);
            obj.sprite = sprite;
            obj
        };
        vm.world.assets.objects = vec![
            make_spr_obj("obj_green", spr_green),
            make_spr_obj("obj_red", spr_red),
            make_spr_obj("obj_blue", spr_blue),
            make_spr_obj("obj_yellow", spr_yellow),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_depth_order"),
            width: 8,
            height: 4,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: Vec::new(),
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        // Case 1 (obj_ch2_scene8 vs px): older sets depth=100000, newer spawns and sets depth=100000.
        let older = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world
            .set_instance_field(older, InstField::Depth, Value::Real(100_000.0))
            .unwrap();
        let newer = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        vm.world
            .set_instance_field(newer, InstField::Depth, Value::Real(100_000.0))
            .unwrap();

        // Case 2 (dynamic depth move): a is created before b, then a moves onto b's depth later.
        let inst_a = vm.spawn(4.0, 0.0, 2, None, 0).unwrap();
        let inst_b = vm.spawn(4.0, 0.0, 3, None, 0).unwrap();
        vm.world
            .set_instance_field(inst_b, InstField::Depth, Value::Real(500.0))
            .unwrap();
        vm.world
            .set_instance_field(inst_a, InstField::Depth, Value::Real(500.0))
            .unwrap();

        vm.tick().unwrap();
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(1, 1),
            [0, 255, 0, 255],
            "older instance at same depth must draw on top of newer instance"
        );
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(5, 1),
            [255, 255, 0, 255],
            "instance moved onto depth later must draw behind instance already at that depth"
        );
    }

    #[test]
    fn same_depth_room_layers_draw_back_to_front() {
        use crate::room_layers::{Layer, LayerData, LayerSprite};

        let mut vm = empty_test_vm();
        vm.program.info.version = [2022, 8, 0, 0];
        vm.program.info.width = 4;
        vm.program.info.height = 4;

        let make_spr = |vm: &mut Vm, rgba: [u8; 4]| {
            let mut c = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    c.plot(x, y, rgba);
                }
            }
            vm.world.assets.graphics.new_sprite(c, [0.0, 0.0]).unwrap()
        };
        let top_spr = make_spr(&mut vm, [255, 0, 0, 255]);
        let back_spr = make_spr(&mut vm, [0, 0, 255, 255]);

        // Room layers are ordered front-to-back in GMS2: earlier layer (red) must draw ON TOP of
        // later layer (blue) when both have the exact same depth (e.g. Ch4 room_dw_church_ripplepuzzle_postgers).
        let mut front_layer = Layer::empty(10, Arc::from("Tiles_new_black"), 1_999_999);
        front_layer.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: 2_000_000,
                name: Arc::from("front"),
                sprite: top_spr,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                tint: 0xFFFF_FFFF,
                speed: 0.0,
                per_step: false,
                frame: 0.0,
                angle: 0.0,
            }],
        };
        let mut back_layer = Layer::empty(11, Arc::from("PARALLAX_1"), 1_999_999);
        back_layer.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: 2_000_001,
                name: Arc::from("back"),
                sprite: back_spr,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                tint: 0xFFFF_FFFF,
                speed: 0.0,
                per_step: false,
                frame: 0.0,
                angle: 0.0,
            }],
        };

        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_same_depth_layers"),
            width: 4,
            height: 4,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: vec![front_layer, back_layer],
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();
        vm.tick().unwrap();

        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(1, 1),
            [255, 0, 0, 255],
            "earlier room layer at same depth must draw on top of later layer"
        );
    }

    #[test]
    fn dynamic_depth_instance_draws_behind_room_layer_at_same_depth() {
        use crate::room_layers::{Layer, LayerData, LayerSprite};

        let mut vm = empty_test_vm();
        vm.program.info.version = [2022, 8, 0, 0];
        vm.program.info.width = 4;
        vm.program.info.height = 4;

        let make_spr = |vm: &mut Vm, rgba: [u8; 4]| {
            let mut c = Canvas::new(4, 4).unwrap();
            for y in 0..4 {
                for x in 0..4 {
                    c.plot(x, y, rgba);
                }
            }
            vm.world.assets.graphics.new_sprite(c, [0.0, 0.0]).unwrap()
        };
        let spr_beams = make_spr(&mut vm, [0, 128, 255, 255]);
        let spr_black = make_spr(&mut vm, [0, 0, 0, 255]);

        let mut marker_obj = make_object("obj_marker", None);
        marker_obj.sprite = spr_black;
        vm.world.assets.objects = vec![marker_obj];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let mut bg_sprites = Layer::empty(10, Arc::from("BG_Sprites"), 1_000_050);
        bg_sprites.data = LayerData::Assets {
            tiles: Vec::new(),
            sprites: vec![LayerSprite {
                element_id: 2_000_000,
                name: Arc::from("door_beams"),
                sprite: spr_beams,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                tint: 0xffff_ffff,
                speed: 0.0,
                per_step: true,
                frame: 0.0,
                angle: 0.0,
            }],
        };

        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_puzzlecloset_door"),
            width: 4,
            height: 4,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: vec![bg_sprites],
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        let marker = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world
            .set_instance_field(marker, InstField::Depth, Value::Real(1_000_050.0))
            .unwrap();

        vm.tick().unwrap();
        assert_eq!(
            vm.world.canvas.as_ref().unwrap().pixel(1, 1),
            [0, 128, 255, 255],
            "BG_Sprites layer at depth 1000050 must draw on top of dynamic-depth marker at depth 1000050"
        );
    }

    #[test]
    fn object_selector_store_writes_to_all_matching_instances() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let mut child_obj = make_object("obj_astream_child", None);
        child_obj.parent = 0;
        vm.world.assets.objects = vec![
            make_object("obj_astream", None),
            child_obj,
            make_object("obj_other", None),
            make_object("obj_empty", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let id1 = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        let id2 = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        let id_child = vm.spawn(0.0, 0.0, 1, None, 0).unwrap();
        let id_other = vm.spawn(0.0, 0.0, 2, None, 0).unwrap();

        let sym = |name: &str, scope: Option<i32>, inst_field: Option<InstField>| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("bstream", Some(0), None),
            sym("arr", Some(0), None),
            sym("alarm", Some(0), Some(InstField::Alarm)),
            sym("tag", Some(-3), None),
            sym("unused", Some(3), None),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, None);
        // obj_astream.bstream = 20;
        // obj_astream.arr[1] = 77;
        // obj_astream.alarm[3] = 14;
        // all.tag = 99;
        // obj_empty.unused = 1; (must be a no-op, not error)
        vm.program.bodies.push(Body {
            instructions: vec![
                push_i(20),
                ins(Opcode::Store, Type::Variable, Type::Int, 0, 0xa000_0000, Some(0)),
                push_i(77),
                push_i(0),
                push_i(1),
                ins(Opcode::Store, Type::Variable, Type::Int, 0, 0x0000_0000, Some(1)),
                push_i(14),
                push_i(0),
                push_i(3),
                ins(Opcode::Store, Type::Variable, Type::Int, 0, 0x0000_0000, Some(2)),
                push_i(99),
                ins(Opcode::Store, Type::Variable, Type::Int, -3, 0xa000_0000, Some(3)),
                push_i(1),
                ins(Opcode::Store, Type::Variable, Type::Int, 3, 0xa000_0000, Some(4)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("obj_store_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        vm.execute(0, vec![]).unwrap();

        for id in [id1, id2, id_child] {
            assert_eq!(
                vm.world.get_instance_var(id, "bstream").as_ref().map(Value::id),
                Some(20)
            );
            let arr = vm.world.get_instance_var(id, "arr").unwrap();
            assert_eq!(crate::vm::array_get(&arr, 1).unwrap().id(), 77);
            assert_eq!(vm.world.instances.get(&id).unwrap().get_alarm(3), 14);
            assert_eq!(
                vm.world.get_instance_var(id, "tag").as_ref().map(Value::id),
                Some(99)
            );
        }
        assert!(vm.world.get_instance_var(id_other, "bstream").is_none());
        assert!(vm.world.get_instance_var(id_other, "arr").is_none());
        assert_eq!(vm.world.instances.get(&id_other).unwrap().get_alarm(3), -1);
        assert_eq!(
            vm.world
                .get_instance_var(id_other, "tag")
                .as_ref()
                .map(Value::id),
            Some(99)
        );
    }

    #[test]
    fn parameter_string_uses_one_based_indices_for_launch_args() {
        let mut vm = empty_test_vm();
        vm.set_launch_args(vec![
            "launcher".to_string(),
            "switch_-1".to_string(),
            "returning_0".to_string(),
        ]);
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        assert_eq!(
            vm.call_builtin("parameter_count", &ctx, vec![], 0)
                .unwrap()
                .id(),
            3
        );
        let p = |vm: &mut Vm, i: i32| {
            vm.call_builtin("parameter_string", &ctx, vec![Value::Int(i)], 0)
                .unwrap()
                .to_string()
        };
        assert_eq!(p(&mut vm, 0), "test");
        assert_eq!(p(&mut vm, 1), "launcher");
        assert_eq!(p(&mut vm, 2), "switch_-1");
        assert_eq!(p(&mut vm, 3), "returning_0");
        assert_eq!(p(&mut vm, 4), "");
        assert_eq!(p(&mut vm, -1), "");
    }

    #[test]
    fn nested_array_pushac_promotes_scalar_and_oob_argument_index_is_undefined() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str, scope: Option<i32>, arg_kind| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("car_timer", Some(-5), ArgKind::None),
            sym("argument", Some(-15), ArgKind::Array),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, None);
        // global.car_timer = 0; global.car_timer[0][1] = 42; return argument[1];
        vm.program.bodies.push(Body {
            instructions: vec![
                push_i(0),
                ins(Opcode::Store, Type::Variable, Type::Int, -5, 0xa000_0000, Some(0)),
                push_i(42),
                ins(Opcode::Conv, Type::Int, Type::Variable, 0, 0, None),
                push_i(-5),
                push_i(0),
                ins(Opcode::Push, Type::Variable, Type::Real, 0, 0x9000_0000, Some(0)),
                push_i(1),
                ins(Opcode::Extended, Type::Short, Type::Real, -3, 0, None),
                push_i(-15),
                push_i(1),
                ins(Opcode::Push, Type::Variable, Type::Real, 0, 0x0000_0000, Some(1)),
                ins(Opcode::Return, Type::Variable, Type::Real, 0, 0, None),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("pushac_and_arg_oob"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        let ret = vm.execute(0, vec![Value::Int(7)]).unwrap();
        assert!(matches!(ret, Value::Undefined));
        let outer = vm.globals.get("car_timer").unwrap();
        let inner = crate::vm::array_get(outer, 0).unwrap();
        assert_eq!(crate::vm::array_get(&inner, 1).unwrap().id(), 42);
    }

    #[test]
    fn static_constructor_method_binds_dynamically_to_calling_struct() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.symbols = vec![Symbol {
            name: Arc::from("val"),
            scope: Some(-1),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        }];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Return, Type::Variable, Type::Real, 0, 0, None),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("static_getter"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        let ctx = Context::default();
        vm.reset_budget();
        let m = vm
            .bind_method(&Value::Function(0), Value::Int(-16), &ctx)
            .unwrap();
        let obj = std::rc::Rc::new(std::cell::RefCell::new(crate::value::StructData::default()));
        obj.borrow_mut().insert(Arc::from("val"), Value::Int(123));
        let out = vm
            .call_value(m, Value::Struct(obj), &ctx, vec![], 0)
            .unwrap();
        assert_eq!(out.id(), 123);
    }

    #[test]
    fn destroyed_instance_method_preserves_detached_scope_for_layer_scripts() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(make_object("obj_layershader", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.world.layers.push(Layer::empty(10, Arc::from("LAY"), 0));
        vm.world.canvas = Some(Canvas::new(16, 16).unwrap());

        let sym = |name: &str, scope: Option<i32>| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![sym("tag", Some(-1)), sym("seen", Some(-5))];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // global.seen = self.tag;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Store, Type::Variable, Type::Variable, -5, 0xa000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("layer_cb"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        let id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.world
            .set_instance_var(id, Arc::from("tag"), Value::Int(777))
            .unwrap();
        let ctx = Context::instance(id);
        let m = vm
            .call_builtin("method", &ctx, vec![Value::Int(-1), Value::Function(0)], 0)
            .unwrap();
        vm.call_builtin("layer_script_begin", &ctx, vec![Value::Int(10), m], 0)
            .unwrap();
        vm.destroy_instance(id, false, 0).unwrap();
        vm.world.remove_destroyed();
        assert!(!vm.world.instances.contains_key(&id));

        // Also test invalid script id 0 on layer_script_end is skipped during draw.
        vm.call_builtin(
            "layer_script_end",
            &Context::default(),
            vec![Value::Int(10), Value::Int(0)],
            0,
        )
        .unwrap();
        vm.reset_budget();
        vm.draw_room_assets().unwrap();
        assert_eq!(vm.globals.get("seen").map(Value::id), Some(777));
    }

    #[test]
    fn negative_sprite_draws_and_missing_sprite_getters_do_not_crash() {
        let mut vm = empty_test_vm();
        let mut canvas = Canvas::new(16, 16).unwrap();
        let mut draw = crate::render_state::default_sprite_draw([0.0, 0.0]);
        draw.id = -4;
        vm.world.assets.graphics.draw(&mut canvas, &draw).unwrap();
        draw.id = -1;
        vm.world.assets.graphics.draw(&mut canvas, &draw).unwrap();

        let ctx = Context::default();
        assert_eq!(
            vm.call_builtin("sprite_get_name", &ctx, vec![Value::Int(-1)], 0)
                .unwrap()
                .to_string(),
            "<undefined>"
        );
        for builtin in [
            "sprite_get_width",
            "sprite_get_height",
            "sprite_get_xoffset",
            "sprite_get_yoffset",
            "sprite_get_number",
            "sprite_get_speed",
            "sprite_get_speed_type",
            "sprite_get_bbox_left",
            "sprite_get_bbox_top",
            "sprite_get_bbox_right",
            "sprite_get_bbox_bottom",
            "sprite_get_bbox_mode",
        ] {
            assert_eq!(
                vm.call_builtin(builtin, &ctx, vec![Value::Int(-1)], 0)
                    .unwrap()
                    .real(),
                0.0,
                "{builtin}(-1)"
            );
        }
    }

    #[test]
    fn instance_create_depth_and_layer_apply_var_struct_between_precreate_and_create() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        let sym = |name: &str, scope: Option<i32>| Symbol {
            name: Arc::from(name),
            scope,
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![sym("sides", Some(-1)), sym("seen_in_create", Some(-1))];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // PreCreate (code 0): self.sides = 4;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::PushShort, Type::Short, Type::Real, 4, 0, None),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(0)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("obj_precreate"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        // Create (code 1): self.seen_in_create = self.sides;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Store, Type::Variable, Type::Variable, -1, 0xa000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("obj_create"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 1,
            entry: 0,
            fast_locals: 0,
        });

        let mut obj = make_object("obj_shuriken", None);
        obj.events.insert((14, 0), vec![0]); // PreCreate
        obj.events.insert((0, 0), vec![1]); // Create
        vm.world.assets.objects.push(obj);
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.world
            .layers
            .push(Layer::empty(30, Arc::from("INST"), 0));

        let make_vars = |val: i32| {
            let mut data = crate::value::StructData::default();
            data.insert(Arc::from("sides"), Value::Int(val));
            data.insert(Arc::from("image_xscale"), Value::Real(2.5));
            Value::Struct(std::rc::Rc::new(std::cell::RefCell::new(data)))
        };

        let ctx = Context::default();
        vm.reset_budget();
        let id1 = vm
            .call_builtin(
                "instance_create_depth",
                &ctx,
                vec![
                    Value::Real(10.0),
                    Value::Real(20.0),
                    Value::Int(5),
                    Value::Int(0),
                    make_vars(0),
                ],
                0,
            )
            .unwrap()
            .id();
        assert_eq!(
            vm.world.get_instance_var(id1, "seen_in_create").map(|v| v.id()),
            Some(0)
        );
        assert_eq!(vm.world.instances.get(&id1).unwrap().image_xscale, 2.5);

        let id2 = vm
            .call_builtin(
                "instance_create_layer",
                &ctx,
                vec![
                    Value::Real(30.0),
                    Value::Real(40.0),
                    Value::Text(Arc::from("INST")),
                    Value::Int(0),
                    make_vars(7),
                ],
                0,
            )
            .unwrap()
            .id();
        assert_eq!(
            vm.world.get_instance_var(id2, "seen_in_create").map(|v| v.id()),
            Some(7)
        );
    }

    #[test]
    fn precise_bitmask_and_rotated_rect_collisions() {
        let mut vm = empty_test_vm();
        // Sprite 0: 75x75 hollow square frame (2px border, origin at 37,37) like spr_battlebg_0
        let box_canvas = Canvas::new(75, 75).unwrap();
        let spr_box = vm
            .world
            .assets
            .graphics
            .new_sprite(box_canvas, [37.0, 37.0])
            .unwrap();
        let stride = 75usize.div_ceil(8);
        let mut frame0_mask = vec![0u8; stride * 75];
        let mut frame1_mask = vec![0u8; stride * 75];
        for y in 0..75usize {
            for x in 0..75usize {
                let border = x < 2 || x >= 73 || y < 2 || y >= 73;
                let dst = if border { &mut frame0_mask } else { &mut frame1_mask };
                dst[y * stride + (x >> 3)] |= 1 << (7 - (x & 7));
            }
        }
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(spr_box, 1, vec![frame0_mask, frame1_mask]);

        // Sprite 1: 16x16 solid heart (origin 0,0, sep_masks = 0)
        let heart_canvas = Canvas::new(16, 16).unwrap();
        let spr_heart = vm
            .world
            .assets
            .graphics
            .new_sprite(heart_canvas, [0.0, 0.0])
            .unwrap();

        // Sprite 2: 40x8 rotated-rect bar (origin 20,4, sep_masks = 2)
        let bar_canvas = Canvas::new(40, 8).unwrap();
        let spr_bar = vm
            .world
            .assets
            .graphics
            .new_sprite(bar_canvas, [20.0, 4.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(spr_bar, 2, Vec::new());

        vm.world.assets.objects.push(make_object("obj_box", None));
        vm.world.assets.objects.push(make_object("obj_heart", None));
        vm.world.assets.objects.push(make_object("obj_bar", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Place hollow box at (320, 170) scaled 2x -> world [246, 396) x [96, 246),
        // walls at [246..250), [392..396), [96..100), [242..246).
        let box_id = vm.spawn(320.0, 170.0, 0, None, 0).unwrap();
        {
            let b = vm.world.instances.get_mut(&box_id).unwrap();
            b.sprite_index = spr_box;
            b.image_xscale = 2.0;
            b.image_yscale = 2.0;
            b.image_index = 0.0;
        }
        let heart_id = vm.spawn(312.0, 162.0, 1, None, 0).unwrap();
        vm.world.instances.get_mut(&heart_id).unwrap().sprite_index = spr_heart;

        // Heart in center of hollow box does NOT collide with border frame 0
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 162.0], 0, false), None);
        // Flush inside all 4 walls -> still free
        assert_eq!(vm.world.instance_collision(heart_id, [250.0, 162.0], 0, false), None);
        assert_eq!(vm.world.instance_collision(heart_id, [376.0, 162.0], 0, false), None);
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 100.0], 0, false), None);
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 226.0], 0, false), None);
        // Touching any of the 4 green walls (including sub-pixel 0.2px overlap!) -> collides
        assert_eq!(vm.world.instance_collision(heart_id, [249.8, 162.0], 0, false), Some(box_id));
        assert_eq!(vm.world.instance_collision(heart_id, [376.2, 162.0], 0, false), Some(box_id));
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 99.5], 0, false), Some(box_id));
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 226.5], 0, false), Some(box_id));

        // Switching box to frame 1 (filled interior mask) -> heart in center NOW collides
        vm.world.instances.get_mut(&box_id).unwrap().image_index = 1.0;
        assert_eq!(vm.world.instance_collision(heart_id, [312.0, 162.0], 0, false), Some(box_id));
        vm.world.instances.get_mut(&box_id).unwrap().image_index = 0.0;

        // Point & line shape collisions honor `precise`
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([320.0, 170.0]), 0, None, true),
            None
        );
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([320.0, 170.0]), 0, None, false),
            Some(box_id)
        );
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([247.0, 170.0]), 0, None, true),
            Some(box_id)
        );
        assert_eq!(
            vm.world.collision_shape(
                CollisionShape::Line([260.0, 170.0], [380.0, 170.0]),
                0,
                None,
                true
            ),
            None
        );
        assert_eq!(
            vm.world.collision_shape(
                CollisionShape::Line([240.0, 170.0], [260.0, 170.0]),
                0,
                None,
                true
            ),
            Some(box_id)
        );

        // Rotated rect (sep_masks = 2) at 45 degrees: corners of its AABB do NOT collide,
        // while points on the diagonal bar DO collide!
        let bar_id = vm.spawn(100.0, 100.0, 2, None, 0).unwrap();
        {
            let bar = vm.world.instances.get_mut(&bar_id).unwrap();
            bar.sprite_index = spr_bar;
            bar.image_angle = 45.0;
        }
        // Corner of AABB (around 86, 86) is empty space outside the 45-degree bar
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([86.0, 86.0]), 2, None, true),
            None
        );
        // Rotated Rectangle (sep_masks == 2) still tests OBB even with prec=false in GMS2
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([86.0, 86.0]), 2, None, false),
            None
        );
        // Center and point along rotated axis (+10, -10) ARE inside the bar
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([100.0, 100.0]), 2, None, true),
            Some(bar_id)
        );
        assert_eq!(
            vm.world
                .collision_shape(CollisionShape::Point([110.0, 90.0]), 2, None, true),
            Some(bar_id)
        );
        // Heart near empty corner of rotated bar's AABB does NOT collide via SAT
        assert_eq!(vm.world.instance_collision(heart_id, [74.0, 74.0], 2, false), None);
        // Heart overlapping the rotated bar center DOES collide
        assert_eq!(
            vm.world.instance_collision(heart_id, [92.0, 92.0], 2, false),
            Some(bar_id)
        );
    }

    #[test]
    fn image_index_set_in_step_is_preserved_during_draw_then_advances() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, InstField, Symbol};

        let mut vm = empty_test_vm();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite_frames(
                vec![Canvas::new(8, 8).unwrap(), Canvas::new(8, 8).unwrap()],
                [0.0, 0.0],
            )
            .unwrap();
        let sym = |name: &str, inst_field: Option<InstField>| Symbol {
            name: Arc::from(name),
            scope: Some(-1),
            arg_kind: ArgKind::None,
            inst_field,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("image_index", Some(InstField::ImageIndex)),
            sym("seen_in_draw", None),
            sym("anim_ends", None),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // Code 0 (Step): self.image_index = 0;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::PushShort, Type::Short, Type::Real, 0, 0, None),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(0)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("step_reset_idx"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });
        // Code 1 (Draw): self.seen_in_draw = self.image_index;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0)),
                ins(Opcode::Store, Type::Variable, Type::Variable, -1, 0xa000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("draw_record_idx"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 1,
            entry: 0,
            fast_locals: 0,
        });
        // Code 2 (Animation End): self.anim_ends = 1;
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::PushShort, Type::Short, Type::Real, 1, 0, None),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(2)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("anim_end_flag"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 2,
            entry: 0,
            fast_locals: 0,
        });

        // Object 0: like obj_npc_doubter (Step pins image_index = 0 while image_speed = 0.2)
        let mut doubter = make_object("obj_doubter", None);
        doubter.sprite = spr;
        doubter.events.insert((3, 0), vec![0]); // Step
        doubter.events.insert((8, 0), vec![1]); // Draw
        // Object 1: normal animated sprite (2 frames, image_speed = 1.0)
        let mut anim = make_object("obj_anim", None);
        anim.sprite = spr;
        anim.events.insert((8, 0), vec![1]); // Draw
        anim.events.insert((7, 7), vec![2]); // Other -> Animation End
        vm.world.assets.objects.push(doubter);
        vm.world.assets.objects.push(anim);
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.program.info.width = 32;
        vm.program.info.height = 32;
        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_anim_test"),
            width: 32,
            height: 32,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: Vec::new(),
            views_enabled: false,
            views: Vec::new(),
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        let doubter_id = vm.spawn(10.0, 10.0, 0, None, 0).unwrap();
        vm.world.instances.get_mut(&doubter_id).unwrap().image_speed = 0.2;
        let anim_id = vm.spawn(20.0, 20.0, 1, None, 0).unwrap();
        vm.world.instances.get_mut(&anim_id).unwrap().image_speed = 1.0;

        // Tick 0: both draw with image_index == 0.0, then advance after draw
        vm.tick().unwrap();
        assert_eq!(
            vm.world.get_instance_var(doubter_id, "seen_in_draw").map(|v| v.real()),
            Some(0.0)
        );
        assert!(
            (vm.world.instances.get(&doubter_id).unwrap().image_index - 0.2).abs() < 1e-6
        );
        assert_eq!(
            vm.world.get_instance_var(anim_id, "seen_in_draw").map(|v| v.real()),
            Some(0.0)
        );
        assert_eq!(vm.world.instances.get(&anim_id).unwrap().image_index, 1.0);
        assert!(vm.world.get_instance_var(anim_id, "anim_ends").is_none());

        // Tick 1: doubter STILL draws with 0.0; anim draws frame 1 then wraps and fires Animation End
        vm.tick().unwrap();
        assert_eq!(
            vm.world.get_instance_var(doubter_id, "seen_in_draw").map(|v| v.real()),
            Some(0.0)
        );
        assert_eq!(
            vm.world.get_instance_var(anim_id, "seen_in_draw").map(|v| v.real()),
            Some(1.0)
        );
        assert_eq!(vm.world.instances.get(&anim_id).unwrap().image_index, 0.0);
        assert_eq!(
            vm.world.get_instance_var(anim_id, "anim_ends").map(|v| v.id()),
            Some(1)
        );
    }

    #[test]
    fn centered_camera_fractional_target_and_defensive_builtins_do_not_crash() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(make_object("obj_player", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        vm.program.info.width = 640;
        vm.program.info.height = 480;
        vm.world.assets.rooms = vec![Room {
            name: Arc::from("rm_cam_test"),
            width: 640,
            height: 480,
            speed: 30,
            color: Color::BLACK,
            clear: true,
            preserve_display: false,
            persistent: false,
            creation: None,
            placements: Vec::new(),
            layers: Vec::new(),
            views_enabled: true,
            views: vec![View {
                visible: true,
                x: 0,
                y: 0,
                width: 320,
                height: 240,
                port_x: 0,
                port_y: 0,
                port_width: 640,
                port_height: 480,
                border: [160, 120],
                speed: [-1, -1],
                target: 0,
            }],
        }];
        vm.program.info.room_order = vec![0];
        vm.start_game().unwrap();

        // Exact fractional coordinate where (at - size) + border > at - border by 1 ULP
        // (reproduces Ch1 room_schoollobby Susie chalk run transition).
        let id = vm.spawn(449.0178542964169, 63.000258164455055, 0, None, 0).unwrap();
        vm.tick().unwrap();

        let ctx = Context::instance(id);
        // Deleted dynamic sprite draw & mutators must be safe no-ops (reproduces Ch2/Ch3 battle crash).
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap();
        let dyn_spr = vm
            .call_builtin(
                "sprite_create_from_surface",
                &ctx,
                vec![
                    surf.clone(),
                    Value::Int(0),
                    Value::Int(0),
                    Value::Int(8),
                    Value::Int(8),
                    Value::Bool(false),
                    Value::Bool(false),
                    Value::Int(0),
                    Value::Int(0),
                ],
                0,
            )
            .unwrap();
        assert!(dyn_spr.id() >= 0);
        vm.call_builtin("sprite_delete", &ctx, vec![dyn_spr.clone()], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![dyn_spr.clone(), Value::Int(0), Value::Int(0), Value::Int(0)],
            0,
        )
        .unwrap();
        vm.call_builtin(
            "sprite_set_offset",
            &ctx,
            vec![dyn_spr.clone(), Value::Int(1), Value::Int(1)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("sprite_duplicate", &ctx, vec![dyn_spr], 0)
                .unwrap()
                .id(),
            -1
        );

        // Zero-sized surface_create must clamp to 1x1 rather than erroring (Ch5 room_darkbulbTest).
        let zero_surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(0), Value::Int(0)], 0)
            .unwrap();
        assert!(zero_surf.id() > 0);
        vm.call_builtin("surface_free", &ctx, vec![zero_surf], 0).unwrap();
        vm.call_builtin("surface_free", &ctx, vec![surf], 0).unwrap();

        // variable_instance_get/set on noone (-4) must safely no-op / return undefined.
        assert!(matches!(
            vm.call_builtin(
                "variable_instance_get",
                &ctx,
                vec![Value::Int(-4), Value::Text(Arc::from("x"))],
                0,
            )
            .unwrap(),
            Value::Undefined
        ));
        vm.call_builtin(
            "variable_instance_set",
            &ctx,
            vec![Value::Int(-4), Value::Text(Arc::from("x")), Value::Int(10)],
            0,
        )
        .unwrap();

        // ds_list_delete with -1 (from ds_list_find_index miss) must be a no-op (Ch4 organ battles).
        let list = vm.call_builtin("ds_list_create", &ctx, vec![], 0).unwrap();
        vm.call_builtin("ds_list_add", &ctx, vec![list.clone(), Value::Int(42)], 0)
            .unwrap();
        vm.call_builtin("ds_list_delete", &ctx, vec![list.clone(), Value::Int(-1)], 0)
            .unwrap();
        assert_eq!(
            vm.call_builtin("ds_list_size", &ctx, vec![list.clone()], 0)
                .unwrap()
                .id(),
            1
        );
        vm.call_builtin("ds_list_destroy", &ctx, vec![list], 0).unwrap();

        // array_delete with negative index counts from end.
        let arr = Value::array(vec![Value::Int(10), Value::Int(20), Value::Int(30)]);
        vm.call_builtin(
            "array_delete",
            &ctx,
            vec![arr.clone(), Value::Int(-1), Value::Int(1)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.call_builtin("array_length", &ctx, vec![arr], 0)
                .unwrap()
                .id(),
            2
        );
    }

    #[test]
    fn application_size_initialized_from_first_room_before_draw() {
        let mut vm = empty_test_vm();
        vm.world.assets.rooms = vec![
            Room {
                name: Arc::from("ROOM_INITIALIZE"),
                width: 640,
                height: 480,
                speed: 30,
                color: Color(0),
                clear: true,
                preserve_display: false,
                persistent: false,
                creation: None,
                placements: vec![],
                layers: vec![],
                views_enabled: false,
                views: vec![],
            },
            Room {
                name: Arc::from("room_intro"),
                width: 640,
                height: 320,
                speed: 30,
                color: Color(0),
                clear: true,
                preserve_display: false,
                persistent: false,
                creation: None,
                placements: vec![],
                layers: vec![],
                views_enabled: true,
                views: vec![View {
                    visible: true,
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 320,
                    port_x: 0,
                    port_y: 0,
                    port_width: 640,
                    port_height: 320,
                    border: [0, 0],
                    speed: [-1, -1],
                    target: -1,
                }],
            },
        ];
        // Enter first room (640x480), then immediately transition to a 640x320 room before
        // draw_frame() ever runs (Deltarune Ch3 boot pattern). Application surface must stay 640x480.
        vm.change_room(0).unwrap();
        assert_eq!(vm.world.render.application_size, Some((640, 480)));
        vm.change_room(1).unwrap();
        assert_eq!(vm.world.render.application_size, Some((640, 480)));
        vm.draw_frame().unwrap();
        assert_eq!(vm.frame().map(|f| f.dimensions()), Some((640, 480)));
    }

    #[test]
    fn negative_speed_friction_preserves_direction() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(Object {
            name: Arc::from("obj_spade"),
            sprite: -1,
            solid: false,
            visible: true,
            depth: 0,
            persistent: false,
            parent: -1,
            mask: -1,
            ancestors: vec![0],
            events: FxHashMap::default(),
            resolved_events: FxHashMap::default(),
            has_draw_event: false,
            collision_targets: vec![],
        });
        let ctx = Context::default();
        let id = vm.call_builtin("instance_create_depth", &ctx, vec![Value::Real(100.0), Value::Real(100.0), Value::Real(0.0), Value::Int(0)], 0).unwrap().id();
        vm.world.set_instance_field(id, InstField::Direction, Value::Real(270.0)).unwrap();
        vm.world.set_instance_field(id, InstField::Speed, Value::Real(-4.0)).unwrap();
        vm.world.set_instance_field(id, InstField::Friction, Value::Real(0.5)).unwrap();

        // Step motion 10 times until speed reaches 0: direction must remain 270.0!
        for _ in 0..10 {
            vm.tick().unwrap();
        }
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.direction - 270.0).abs() < 1e-6, "direction flipped to {}", inst.direction);
        assert_eq!(inst.speed, 0.0);
        assert!(inst.y < 100.0, "negative speed along 270 deg should move upward");

        // Now launch forward with positive speed: must move downward (y increasing).
        let y_before = inst.y;
        vm.world.set_instance_field(id, InstField::Speed, Value::Real(10.0)).unwrap();
        vm.world.set_instance_field(id, InstField::Friction, Value::Real(-1.0)).unwrap();
        vm.tick().unwrap();
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.direction - 270.0).abs() < 1e-6);
        assert!((inst.speed - 11.0).abs() < 1e-6);
        assert!(inst.y > y_before, "positive speed along 270 deg should move downward");
    }

    #[test]
    fn shared_save_root_across_chapters_and_legacy_fallback() {
        let base = std::env::temp_dir().join(format!("gmvm-saves-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ch1_dir = base.join("chapter1_windows");
        let ch2_dir = base.join("chapter2_windows");
        let shared_dir = base.join("shared_DELTARUNE");
        std::fs::create_dir_all(&ch1_dir).unwrap();
        std::fs::create_dir_all(&ch2_dir).unwrap();
        // Legacy save sitting next to Ch1 data.win
        std::fs::write(ch1_dir.join("legacy.ini"), "[G]\nName=KRIS\n").unwrap();

        let mut vm1 = empty_test_vm();
        vm1.program.info.name = Arc::from("DELTARUNE");
        vm1.program.info.display_name = Arc::from("DELTARUNE Chapter 1");
        vm1.set_game_directory(ch1_dir.clone());
        assert_eq!(vm1.save_namespace(), "DELTARUNE");
        vm1.set_save_directory(shared_dir.clone());

        let ctx = Context::default();
        // Legacy ini next to Ch1 data.win still reads via fallback!
        vm1.call_builtin("ini_open", &ctx, vec![Value::Text(Arc::from("legacy.ini"))], 0).unwrap();
        let legacy_name = vm1.call_builtin(
            "ini_read_string",
            &ctx,
            vec![Value::Text(Arc::from("G")), Value::Text(Arc::from("Name")), Value::Text(Arc::from(""))],
            0,
        ).unwrap();
        assert_eq!(legacy_name.to_string(), "KRIS");
        vm1.call_builtin("ini_close", &ctx, vec![], 0).unwrap();

        // Write a Ch1 save file -> lands in shared_dir
        let fh = vm1.call_builtin("file_text_open_write", &ctx, vec![Value::Text(Arc::from("filech1_0"))], 0).unwrap().id();
        assert!(fh >= 0);
        vm1.call_builtin("file_text_write_string", &ctx, vec![Value::Int(fh), Value::Text(Arc::from("KRIS_CH1_SAVE"))], 0).unwrap();
        vm1.call_builtin("file_text_close", &ctx, vec![Value::Int(fh)], 0).unwrap();
        assert!(shared_dir.join("filech1_0").is_file());

        // Now boot Chapter 2 in a completely different game directory, sharing shared_dir
        let mut vm2 = empty_test_vm();
        vm2.program.info.name = Arc::from("DELTARUNE");
        vm2.program.info.display_name = Arc::from("DELTARUNE Chapter 2");
        vm2.set_game_directory(ch2_dir.clone());
        assert_eq!(vm2.save_namespace(), "DELTARUNE");
        vm2.set_save_directory(shared_dir.clone());

        let exists = vm2.call_builtin("file_exists", &ctx, vec![Value::Text(Arc::from("filech1_0"))], 0).unwrap();
        assert!(exists.truth(), "Chapter 2 must see Chapter 1 save in shared save_root");
        let rh = vm2.call_builtin("file_text_open_read", &ctx, vec![Value::Text(Arc::from("filech1_0"))], 0).unwrap().id();
        assert!(rh >= 0);
        let content = vm2.call_builtin("file_text_read_string", &ctx, vec![Value::Int(rh)], 0).unwrap();
        assert_eq!(content.to_string(), "KRIS_CH1_SAVE");
        vm2.call_builtin("file_text_close", &ctx, vec![Value::Int(rh)], 0).unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }


    #[test]
    fn image_alpha_preserves_out_of_range_values() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(Object {
            name: Arc::from("obj_fadewhite"),
            sprite: -1,
            solid: false,
            visible: true,
            depth: 0,
            persistent: false,
            parent: -1,
            mask: -1,
            ancestors: vec![0],
            events: FxHashMap::default(),
            resolved_events: FxHashMap::default(),
            has_draw_event: false,
            collision_targets: vec![],
        });
        let ctx = Context::default();
        let id = vm.call_builtin(
            "instance_create_depth",
            &ctx,
            vec![Value::Real(0.0), Value::Real(0.0), Value::Real(-100.0), Value::Int(0)],
            0,
        ).unwrap().id();
        // GameMaker stores image_alpha unclamped; clamping happens only at render time.
        // DELTARUNE Jevil NEO (Final Chaos) relies on image_alpha = -0.3 -> >= 1.3 -> <= 0.0.
        vm.world.set_instance_field(id, InstField::ImageAlpha, Value::Real(-0.3)).unwrap();
        let v1 = vm.world.get_instance_field(id, InstField::ImageAlpha).unwrap().real();
        assert!((v1 - (-0.3)).abs() < 1e-9, "expected -0.3, got {v1}");
        vm.world.set_instance_field(id, InstField::ImageAlpha, Value::Real(1.35)).unwrap();
        let v2 = vm.world.get_instance_field(id, InstField::ImageAlpha).unwrap().real();
        assert!(v2 >= 1.3, "expected >= 1.3, got {v2}");
        // Render color clamping still keeps alpha in 0..=255.
        assert_eq!(Color(0x00ff_ffff).rgba(-0.3)[3], 0);
        assert_eq!(Color(0x00ff_ffff).rgba(1.35)[3], 255);
    }

    #[test]
    fn path_start_relative_and_smooth_curves() {
        let mut p = PathAsset {
            name: Arc::from("test_path"),
            smooth: false,
            closed: false,
            precision: 4,
            points: vec![[10.0, 20.0, 100.0], [110.0, 20.0, 100.0]],
        };
        assert!((p.length() - 100.0).abs() < 1e-6);
        // Relative transform: instance starts at (300, 400), path starts at (10, 20).
        let start = p.sample(0.0);
        let mid = PathAsset::transform_point(p.sample(0.5), start, [300.0, 400.0], 1.0, 0.0);
        assert!((mid[0] - 350.0).abs() < 1e-6 && (mid[1] - 400.0).abs() < 1e-6);
        let end = PathAsset::transform_point(p.sample(1.0), start, [300.0, 400.0], 1.0, 0.0);
        assert!((end[0] - 400.0).abs() < 1e-6 && (end[1] - 400.0).abs() < 1e-6);

        // Smooth curve should bend smoothly through midpoint instead of sharp corner at (100, 0).
        p.smooth = true;
        p.points = vec![[0.0, 0.0, 100.0], [100.0, 0.0, 100.0], [100.0, 100.0, 100.0]];
        let corner_sample = p.sample(0.5);
        assert!(
            corner_sample[0] < 95.0 && corner_sample[1] > 5.0,
            "expected smooth bend away from corner (100,0), got {:?}",
            corner_sample
        );
    }

    #[test]
    fn setowner_triggers_copy_on_write_for_shared_arrays() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.program.symbols = vec![
            Symbol {
                name: Arc::from("cached"),
                scope: Some(-5),
                arg_kind: ArgKind::None,
                inst_field: None,
                builtin_var: None,
                call_target: CallTarget::Builtin,
            },
            Symbol {
                name: Arc::from("local_copy"),
                scope: Some(-5),
                arg_kind: ArgKind::None,
                inst_field: None,
                builtin_var: None,
                call_target: CallTarget::Builtin,
            },
        ];
        let ins = |opcode, first, second, immediate, operand, symbol| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison: 0,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        let push_i = |v: i16| ins(Opcode::PushShort, Type::Short, Type::Real, v, 0, None);
        // Simulate: setowner(-5); global.local_copy[0] = 99;
        vm.program.bodies.push(Body {
            instructions: vec![
                push_i(99),
                push_i(-5),
                ins(Opcode::Extended, Type::Int, Type::Real, -5, 0, None),
                push_i(-5),
                push_i(0),
                ins(Opcode::Store, Type::Variable, Type::Int, -5, 0x0000_0000, Some(1)),
            ],
        });
        vm.program.codes.push(Code {
            name: Arc::from("cow_test"),
            locals: 0,
            arguments: 0,
            body: 0,
            offset: 0,
            byte_len: 0,
            entry: 0,
            fast_locals: 0,
        });

        let shared = Value::array(vec![Value::Int(10), Value::Int(20)]);
        vm.globals.insert(Arc::from("cached"), shared.clone());
        vm.globals.insert(Arc::from("local_copy"), shared);

        vm.execute(0, vec![]).unwrap();

        let cached_arr = match vm.globals.get("cached").unwrap() {
            Value::Array(a) => a.borrow().clone(),
            other => panic!("expected array, got {other:?}"),
        };
        let copy_arr = match vm.globals.get("local_copy").unwrap() {
            Value::Array(a) => a.borrow().clone(),
            other => panic!("expected array, got {other:?}"),
        };
        assert_eq!(cached_arr[0].integer(), 10, "shared cached array must not be mutated");
        assert_eq!(copy_arr[0].integer(), 99, "local_copy must have the updated element");
    }

    #[test]
    fn path_movement_updates_instance_direction() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_runner", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        // Horizontal path going left from (100, 50) to (0, 50)
        vm.world.assets.paths.push(Some(PathAsset {
            name: Arc::from("pth_left"),
            smooth: false,
            closed: false,
            precision: 4,
            points: vec![[100.0, 50.0, 100.0], [0.0, 50.0, 100.0]],
        }));
        let id = vm.spawn(100.0, 50.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.path_index = 0;
        inst.path_speed = 10.0;
        inst.path_position = 0.0;
        inst.path_scale = 1.0;
        inst.path_anchor = [0.0, 0.0];
        inst.path_origin = [0.0, 0.0];
        inst.direction = 0.0;

        vm.move_instances().unwrap();
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.x - 90.0).abs() < 1e-6);
        assert!(
            (inst.direction - 180.0).abs() < 1e-6,
            "expected direction 180.0 when moving left along path, got {}",
            inst.direction
        );
    }

    #[test]
    fn overlaps_ignores_subpixel_f32_room_scale_drift() {
        let mut vm = empty_test_vm();
        // 40x40 climbable wall tile (spr_climb_climbabletile: bbox 0..39, origin 0,0)
        let wall_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(40, 40).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(wall_spr, [0, 0, 39, 39])
            .unwrap();
        // Kris climb mask (spr_kris_climb_new_mask: bbox 5..24, 13..32, origin 15,23, scale 2 -> [-20..20])
        let kris_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(29, 42).unwrap(), [15.0, 23.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(kris_spr, [5, 13, 24, 32])
            .unwrap();

        vm.world.assets.objects = vec![
            make_object("obj_climb_climbable", None),
            make_object("obj_climb_kris", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let wall_id = vm.spawn(2440.0, 3360.0, 0, None, 0).unwrap();
        let wall = vm.world.instances.get_mut(&wall_id).unwrap();
        wall.sprite_index = wall_spr;
        wall.image_xscale = 8.0;
        // Actual f32 room-editor scale from room_dw_church_holywatercooler
        wall.image_yscale = f64::from(1.00000155_f32);

        let kris_id = vm.spawn(2660.0, 3380.0, 1, None, 0).unwrap();
        let kris = vm.world.instances.get_mut(&kris_id).unwrap();
        kris.sprite_index = kris_spr;
        kris.image_xscale = 2.0;
        kris.image_yscale = 2.0;

        let wall_inst = vm.world.instances.get(&wall_id).unwrap();
        let kris_inst = vm.world.instances.get(&kris_id).unwrap();
        // On the wall row (y=3380, bounds 3360..3400): must collide.
        assert!(vm.world.instances_collide(
            kris_inst,
            [2660.0, 3380.0],
            wall_inst,
            [2440.0, 3360.0]
        ));
        // One full tile below the wall (y=3420, bounds 3400..3440): must NOT collide despite 0.00006 px drift.
        assert!(!vm.world.instances_collide(
            kris_inst,
            [2660.0, 3420.0],
            wall_inst,
            [2440.0, 3360.0]
        ));
    }

    #[test]
    fn sprite_collision_bounds_clamped_to_sprite_dimensions() {
        let mut vm = empty_test_vm();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(19, 38).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(spr, [0, 25, 18, 38])
            .unwrap();
        vm.world.assets.objects = vec![make_object("obj_mainchara", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let id = vm.spawn(100.0, 200.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.sprite_index = spr;
        inst.image_xscale = 2.0;
        inst.image_yscale = 2.0;

        let rect = vm.world.bounds(id, [100.0, 200.0]).unwrap();
        assert_eq!(rect, [100.0, 250.0, 138.0, 276.0]);
        assert_eq!(
            vm.world.get_instance_field(id, InstField::BBoxBottom).unwrap().real(),
            275.0
        );

        // Intentionally extended manual bbox (bottom > height) must be preserved
        // so Queen's Mansion fire-painting switches remain reachable.
        let art = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(40, 60).unwrap(), [20.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(art, [0, 0, 39, 69])
            .unwrap();
        let art_id = vm.spawn(200.0, 560.0, 0, None, 0).unwrap();
        let art_inst = vm.world.instances.get_mut(&art_id).unwrap();
        art_inst.sprite_index = art;
        art_inst.image_xscale = 2.0;
        art_inst.image_yscale = 2.0;
        assert_eq!(
            vm.world.bounds(art_id, [200.0, 560.0]).unwrap(),
            [160.0, 560.0, 240.0, 700.0]
        );
    }

    #[test]
    fn fractional_image_speed_reaches_exact_integer_frame() {
        // Regression for DELTARUNE Ch4 Asgore flower pull (spr_asgore_flower_kneel, 4 frames):
        // image_speed = 0.15 for 20 ticks must land on frame 3.0, not 2.99999999999999911 (floor -> 2).
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_asgore_actor", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(56, 63).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_speed(spr, 1.0, true)
            .unwrap();
        if let Some(Some(s)) = vm.world.assets.graphics.sprites.get_mut(spr as usize) {
            s.frames = vec![1, 2, 3, 4];
        }
        let id = vm.spawn(365.0, 320.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&id).unwrap();
            inst.sprite_index = spr;
            inst.image_index = 0.0;
            inst.image_speed = 0.15;
        }
        for _ in 0..20 {
            vm.advance_animations().unwrap();
        }
        let idx = vm.world.instances.get(&id).unwrap().image_index;
        assert_eq!(
            idx.floor(),
            3.0,
            "expected frame 3 after 20 * 0.15_f32, got {idx}"
        );
        assert!(
            (idx - 3.0).abs() < 1e-5,
            "expected ~3.0 after 20 * 0.15_f32, got {idx}"
        );
    }

    #[test]
    fn roaring_knight_droop_up_stays_on_last_frame_with_f32_image_index() {
        // Regression for DELTARUNE Ch3 Roaring Knight cutscene (spr_roaringknight_droop_up, 6 frames):
        // image_speed = 0.2 for 30 ticks in GMS2 f32 accumulates to 5.9999986 (< 6.0 -> frame 5),
        // so it must NOT wrap back to hunched frame 0.
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_ch3_PTB02_roaringknight", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(64, 64).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_speed(spr, 1.0, true)
            .unwrap();
        if let Some(Some(s)) = vm.world.assets.graphics.sprites.get_mut(spr as usize) {
            s.frames = vec![1, 2, 3, 4, 5, 6];
        }
        let id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&id).unwrap();
            inst.sprite_index = spr;
            inst.image_index = 0.0;
            inst.image_speed = 0.2;
        }
        for _ in 0..30 {
            vm.advance_animations().unwrap();
        }
        let idx = vm.world.instances.get(&id).unwrap().image_index;
        assert_eq!(
            idx.floor(),
            5.0,
            "expected upright frame 5 after 30 * 0.2_f32 on 6-frame sprite, got {idx}"
        );
    }

    #[test]
    fn spriteless_instance_advances_image_index_by_image_speed() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_projector_footage", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let id = vm.spawn(240.0, 80.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.sprite_index = -1;
        inst.image_index = 0.0;
        inst.image_speed = 0.25;

        vm.advance_animations().unwrap();
        vm.advance_animations().unwrap();
        let inst = vm.world.instances.get(&id).unwrap();
        assert!((inst.image_index - 0.5).abs() < 1e-9);
    }

    #[test]
    fn zero_image_speed_wraps_manual_image_index_like_gms2() {
        // Regression for DELTARUNE Ch3 Pippins dice (obj_bullet_dice):
        // image_speed == 0, Draw_0 manually does `image_index += 1` and Alarm_1
        // computes `pips = floor(image_index) / 4`. GMS2 wraps image_index into
        // [0, image_number) every frame even when image_speed == 0.
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_bullet_dice", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(32, 32).unwrap(), [16.0, 16.0])
            .unwrap();
        if let Some(Some(s)) = vm.world.assets.graphics.sprites.get_mut(spr as usize) {
            s.frames = vec![0; 12];
        }

        let id = vm.spawn(100.0, 100.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&id).unwrap();
            inst.sprite_index = spr;
            inst.image_speed = 0.0;
            inst.image_index = 12.0;
        }
        vm.advance_animations().unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().image_index, 0.0);

        vm.world.instances.get_mut(&id).unwrap().image_index = 16.0;
        vm.advance_animations().unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().image_index, 4.0);

        vm.world.instances.get_mut(&id).unwrap().image_index = -1.0;
        vm.advance_animations().unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().image_index, 11.0);
    }

    #[test]
    fn rotated_rect_mask_uses_obb_against_precise_heart() {
        let mut vm = empty_test_vm();
        // Diagonal laser with Rectangle mask (sep_masks == 0), matching spr_lasergun_laser.
        let laser_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(39, 13).unwrap(), [0.0, 6.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(laser_spr, [6, 5, 35, 7])
            .unwrap();

        // Precise heart mask (sep_masks == 1), matching spr_dodgeheartmask.
        let heart_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(20, 20).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(heart_spr, [2, 2, 17, 17])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(heart_spr, 1, vec![vec![0xff; 3 * 20]]);

        vm.world.assets.objects = vec![
            make_object("obj_queen_laser", None),
            make_object("obj_heart", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let laser_id = vm.spawn(300.0, 100.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&laser_id).unwrap();
            inst.sprite_index = laser_spr;
            inst.image_xscale = 10.0;
            inst.image_yscale = 1.0;
            inst.image_angle = 315.0; // Diagonal down-right
        }
        let heart_id = vm.spawn(420.0, 110.0, 1, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&heart_id).unwrap();
            inst.sprite_index = heart_spr;
        }

        // Heart at (420, 110) is well inside the laser's AABB [340..560, 100..360]
        // but far away from the thin diagonal beam (y = 100 + (x - 300) -> y = 220 at x = 420).
        let laser = vm.world.instances.get(&laser_id).unwrap();
        let heart = vm.world.instances.get(&heart_id).unwrap();
        assert!(
            !vm.world
                .instances_collide(laser, [laser.x, laser.y], heart, [420.0, 110.0]),
            "empty corner of diagonal laser AABB must not hit precise heart"
        );
        // Heart directly on the diagonal beam (x = 420, y = 210) MUST collide.
        assert!(
            vm.world
                .instances_collide(laser, [laser.x, laser.y], heart, [420.0, 210.0]),
            "diagonal laser beam must hit precise heart on the beam"
        );
    }

    #[test]
    fn rotated_rectangle_mask_uses_obb_even_when_prec_false() {
        let mut vm = empty_test_vm();
        // Matches spr_doorAny in DELTARUNE Ch3 (40x40, sep_masks == 2 / Rotated Rectangle).
        let door_spr = vm
            .world
            .assets
            .graphics
            .new_sprite(crate::graphics::Canvas::new(40, 40).unwrap(), [0.0, 0.0])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_bbox(door_spr, [0, 0, 39, 39])
            .unwrap();
        vm.world
            .assets
            .graphics
            .set_sprite_collision_mask(door_spr, 2, Vec::new());

        vm.world.assets.objects = vec![make_object("obj_doorAny", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        // Exact room_dw_puzzlecloset_0 exit door placement: (191, 274), scale (1, 4), angle -45.
        let door_id = vm.spawn(191.0, 274.0, 0, None, 0).unwrap();
        {
            let inst = vm.world.instances.get_mut(&door_id).unwrap();
            inst.sprite_index = door_spr;
            inst.image_xscale = 1.0;
            inst.image_yscale = 4.0;
            inst.image_angle = -45.0;
        }

        // Kris's spawn bbox at (200, 298) with scale (2, 2) and spr_krisd bbox [0, 25, 18, 38]
        // -> [200, 348, 237, 375]. Inside the door's AABB [77.9, 274, 219.3, 415.4],
        // but outside the -45 deg rotated rectangle (right edge at y=348 is x ~ 173.6).
        let spawn_rect = CollisionShape::Rect([200.0, 348.0, 237.0, 375.0]);
        assert_eq!(
            vm.world.collision_shape(spawn_rect, 0, None, false),
            None,
            "prec=false must still test OBB for Rotated Rectangle (sep_masks == 2) masks"
        );

        // Walking left into the actual angled door strip (x = 140..170, y = 348..375) MUST hit.
        let inside_door = CollisionShape::Rect([140.0, 348.0, 170.0, 375.0]);
        assert_eq!(
            vm.world.collision_shape(inside_door, 0, None, false),
            Some(door_id),
            "walking into the rotated door strip must still trigger collision"
        );
    }

    #[test]
    fn draw_sprite_and_part_respect_draw_set_alpha() {
        let mut vm = empty_test_vm();
        let mut img = Canvas::new(4, 4).unwrap();
        for y in 0..4 {
            for x in 0..4 {
                img.plot(x, y, [255, 255, 255, 255]);
            }
        }
        let spr = vm.world.assets.graphics.new_sprite(img, [0.0, 0.0]).unwrap();
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(4)], 0)
            .unwrap();
        vm.call_builtin("surface_set_target", &ctx, vec![surf.clone()], 0)
            .unwrap();
        vm.call_builtin("draw_clear_alpha", &ctx, vec![Value::Int(0), Value::Real(1.0)], 0)
            .unwrap();

        // draw_sprite_part with draw_set_alpha(0.5) must blend at 50% (fixes obj_legend_neo fire).
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.5)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite_part",
            &ctx,
            vec![
                Value::Int(spr),
                Value::Int(0),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(4.0),
                Value::Real(4.0),
                Value::Real(0.0),
                Value::Real(0.0),
            ],
            0,
        )
        .unwrap();
        let part_px = vm.world.surface(surf.id()).unwrap().pixel(0, 0);
        assert!(
            (126..=129).contains(&part_px[0])
                && (126..=129).contains(&part_px[1])
                && (126..=129).contains(&part_px[2]),
            "expected ~50% blended draw_sprite_part, got {part_px:?}"
        );

        // draw_sprite with draw_set_alpha(0.0) must leave destination untouched.
        vm.call_builtin("draw_set_alpha", &ctx, vec![Value::Real(0.0)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_sprite",
            &ctx,
            vec![Value::Int(spr), Value::Int(0), Value::Real(4.0), Value::Real(0.0)],
            0,
        )
        .unwrap();
        assert_eq!(
            vm.world.surface(surf.id()).unwrap().pixel(4, 0),
            [0, 0, 0, 255]
        );
    }

    #[test]
    fn surface_copy_resets_full_raster_state() {
        let mut vm = empty_test_vm();
        let ctx = Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: None,
        };
        let src_s = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap();
        let dst_s = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap();
        // Fill src_s with opaque cyan [40, 200, 220, 255]
        vm.world
            .surface_mut(src_s.id())
            .unwrap()
            .clear(Color(0x00DCC828), 1.0);
        // Fill dst_s with semi-transparent red
        vm.world
            .surface_mut(dst_s.id())
            .unwrap()
            .clear(Color(0x00140AFA), 0.4);

        // Set adversarial raster state: alpha-only mask, alpha_test, bm_dest_alpha
        vm.world.render.raster.blend = true;
        vm.world.render.raster.color_mask = [false, false, false, true];
        vm.world.render.raster.alpha_test = true;
        vm.world.render.raster.alpha_ref = 200;
        vm.world.render.raster.factors = [7, 8, 7, 8];
        let saved = vm.world.render.raster;

        vm.call_builtin(
            "surface_copy",
            &ctx,
            vec![dst_s.clone(), Value::Real(0.0), Value::Real(0.0), src_s.clone()],
            0,
        )
        .unwrap();
        assert_eq!(vm.world.surface(dst_s.id()).unwrap().pixel(2, 2), [40, 200, 220, 255]);
        assert!(vm.world.render.raster == saved);

        // Also test surface_copy_part with the same adversarial raster state
        vm.world
            .surface_mut(dst_s.id())
            .unwrap()
            .clear(Color(0x001E140A), 0.2);
        let dst_bg = vm.world.surface(dst_s.id()).unwrap().pixel(0, 0);
        vm.call_builtin(
            "surface_copy_part",
            &ctx,
            vec![
                dst_s.clone(),
                Value::Real(2.0),
                Value::Real(2.0),
                src_s,
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(4.0),
                Value::Real(4.0),
            ],
            0,
        )
        .unwrap();
        assert_eq!(vm.world.surface(dst_s.id()).unwrap().pixel(3, 3), [40, 200, 220, 255]);
        assert_eq!(vm.world.surface(dst_s.id()).unwrap().pixel(0, 0), dst_bg);
        assert!(vm.world.render.raster == saved);
    }

    #[test]
    fn with_select_iterates_newest_to_oldest_while_world_select_stays_oldest_first() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects.push(make_object("obj_actor", None));
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();
        let first = vm.spawn(84.0, 177.0, 0, None, 0).unwrap();
        let second = vm.spawn(294.0, 196.0, 0, None, 0).unwrap();
        assert_eq!(vm.world.select(0), vec![first, second]);

        let ctx = Context {
            this: Receiver::Global,
            other: Receiver::Global,
            event: None,
        };
        let with_ids: Vec<i32> = vm
            .select(&Value::Int(0), &ctx)
            .into_iter()
            .filter_map(|r| match r {
                Receiver::Instance(id) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(with_ids, vec![second, first]);
    }

    #[test]
    fn unindexed_alarm_reads_and_writes_slot_zero() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_incense_bullet", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let id = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        vm.program.symbols = vec![Symbol {
            name: Arc::from("alarm"),
            scope: Some(-1),
            arg_kind: ArgKind::None,
            inst_field: Some(InstField::Alarm),
            builtin_var: None,
            call_target: CallTarget::Builtin,
        }];
        let ins = |opcode, first, second, immediate, operand, symbol, comparison| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };
        // Mirrors Ch4 `obj_incense_bullet_Collision_obj_incense_cloud`:
        //   if (alarm < 0) { alarm = 1; }
        vm.program.bodies.push(Body {
            instructions: vec![
                ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0), 0),
                ins(Opcode::PushShort, Type::Short, Type::Real, 0, 0, None, 0),
                ins(Opcode::Compare, Type::Int, Type::Variable, 256, 0, None, 1),
                ins(Opcode::BranchFalse, Type::Real, Type::Real, 0, 0, None, 0),
                ins(Opcode::PushShort, Type::Short, Type::Real, 1, 0, None, 0),
                ins(Opcode::Store, Type::Variable, Type::Int, -1, 0xa000_0000, Some(0), 0),
            ],
        });
        vm.program.bodies[0].instructions[3].target = Some(6);
        vm.program.codes.push(Code {
            name: Arc::from("unindexed_alarm_test"),
            locals: 0,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        vm.reset_budget();
        vm.run_code(0, Context::instance(id), vec![], 0).unwrap();
        assert_eq!(vm.world.instances.get(&id).unwrap().get_alarm(0), 1);
    }

    #[test]
    fn mask_index_negative_falls_back_to_sprite_index() {
        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![make_object("obj_bramble", None)];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let canvas = crate::graphics::Canvas::new(16, 16).unwrap();
        let spr = vm.world.assets.graphics.new_sprite(canvas, [0.0, 0.0]).unwrap();
        let id = vm.spawn(10.0, 20.0, 0, None, 0).unwrap();
        let inst = vm.world.instances.get_mut(&id).unwrap();
        inst.sprite_index = spr;
        inst.mask_index = -1;
        let inst_ref = vm.world.instances.get(&id).unwrap();
        assert_eq!(vm.world.instance_sprite(inst_ref).unwrap().size, [16, 16]);
        // GameMaker treats mask_index = noone (-4) identically to -1:
        // fall back to sprite_index (e.g. DELTARUNE Ch5 obj_bramble Alarm_1).
        vm.world.instances.get_mut(&id).unwrap().mask_index = -4;
        let inst_ref = vm.world.instances.get(&id).unwrap();
        assert_eq!(vm.world.instance_sprite(inst_ref).unwrap().size, [16, 16]);
    }

    #[test]
    fn draw_surface_tiled_ext_matches_gm_rb_channel_order() {
        let mut vm = empty_test_vm();
        vm.world.canvas = Some(crate::graphics::Canvas::new(16, 16).unwrap());
        let ctx = Context::instance(0);
        let surf = vm
            .call_builtin("surface_create", &ctx, vec![Value::Int(8), Value::Int(8)], 0)
            .unwrap()
            .id();
        // Fill surface with pink leaf sprite color RGB(255, 141, 255) = BGR 0xff8dff.
        vm.call_builtin("surface_set_target", &ctx, vec![Value::Int(surf)], 0)
            .unwrap();
        vm.call_builtin(
            "draw_clear_alpha",
            &ctx,
            vec![Value::Int(0x00ff_8dff), Value::Real(1.0)],
            0,
        )
        .unwrap();
        vm.call_builtin("surface_reset_target", &ctx, vec![], 0)
            .unwrap();

        // Draw tiled with obj_leafpetals image_blend 0x327f4c:
        // R/B swap yields blend RGB(50, 127, 76) -> pink * blend = RGB(50, 70, 76).
        vm.call_builtin(
            "draw_surface_tiled_ext",
            &ctx,
            vec![
                Value::Int(surf),
                Value::Real(0.0),
                Value::Real(0.0),
                Value::Real(1.0),
                Value::Real(1.0),
                Value::Int(0x0032_7f4c),
                Value::Real(1.0),
            ],
            0,
        )
        .unwrap();
        let px = vm.world.canvas.as_ref().unwrap().pixel(4, 4);
        assert_eq!(px, [50, 70, 76, 255]);
    }

    #[test]
    fn destroyed_instance_compares_equal_to_noone_and_exits_with_loop() {
        use crate::bytecode::{Instruction, Opcode, Type};
        use crate::program::{ArgKind, Body, CallTarget, Code, Symbol};

        let mut vm = empty_test_vm();
        vm.world.assets.objects = vec![
            make_object("obj_ufohat", None),
            make_object("obj_bullet", None),
        ];
        let (event_objects, any_col) = precompute_object_tables(&mut vm.world.assets.objects);
        vm.world.assets.event_objects = event_objects;
        vm.world.assets.any_collision_events = any_col;
        vm.world.ensure_count_tables();

        let owner = vm.spawn(0.0, 0.0, 0, None, 0).unwrap();
        let bullet0 = vm.spawn(10.0, 10.0, 1, None, 0).unwrap();
        let bullet1 = vm.spawn(20.0, 20.0, 1, None, 0).unwrap();

        vm.world
            .instances
            .get_mut(&bullet0)
            .unwrap()
            .vars
            .insert(Arc::from("previous_bullet"), Value::Int(-4));
        vm.world
            .instances
            .get_mut(&bullet1)
            .unwrap()
            .vars
            .insert(Arc::from("previous_bullet"), Value::Int(bullet0));
        vm.world
            .instances
            .get_mut(&owner)
            .unwrap()
            .vars
            .insert(Arc::from("last_bullet"), Value::Int(bullet1));
        vm.world
            .instances
            .get_mut(&owner)
            .unwrap()
            .vars
            .insert(Arc::from("visited"), Value::Int(0));

        // Live instance does not compare equal to noone (-4).
        assert!(!vm.is_destroyed_instance_vs_noone(&Value::Int(bullet0), &Value::Int(-4)));
        // Arbitrary never-created integer >= INSTANCE_BASE does not compare equal to noone.
        assert!(!vm.is_destroyed_instance_vs_noone(&Value::Int(bullet1 + 999), &Value::Int(-4)));

        // Destroy bullet0 while bullet1 still points to it (exact DELTARUNE Ch5 ufohat_Draw_0 scenario).
        vm.destroy_instance(bullet0, false, 0).unwrap();
        assert!(vm.world.is_destroyed_instance(bullet0));
        assert!(vm.is_destroyed_instance_vs_noone(&Value::Int(bullet0), &Value::Int(-4)));
        assert!(vm.is_destroyed_instance_vs_noone(&Value::Int(-4), &Value::Int(bullet0)));

        let sym = |name: &str, scope: i32| Symbol {
            name: Arc::from(name),
            scope: Some(scope),
            arg_kind: ArgKind::None,
            inst_field: None,
            builtin_var: None,
            call_target: CallTarget::Builtin,
        };
        vm.program.symbols = vec![
            sym("last_bullet", -1),
            sym("lb", -7),
            sym("previous_bullet", -1),
            sym("visited", -2),
        ];
        let ins = |opcode, first, second, immediate, operand, symbol, comparison| Instruction {
            address: 0,
            opcode,
            first,
            second,
            immediate,
            extra: 0,
            comparison,
            operand,
            target: None,
            symbol,
            local_slot: u16::MAX,
        };

        // Mirrors DELTARUNE Ch5 `obj_plat_enm_yellow_ufohat_Draw_0`:
        //   var lb = last_bullet;
        //   while (lb != noone) {
        //       with (lb) {
        //           other.visited += 1;
        //           lb = previous_bullet;
        //       }
        //   }
        let mut instructions = vec![
            // 0: lb = self.last_bullet
            ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(0), 0),
            ins(Opcode::Store, Type::Variable, Type::Variable, -7, 0xa000_0000, Some(1), 0),
            // 2: loop_head: lb != -4
            ins(Opcode::PushLocal, Type::Variable, Type::Real, -7, 0xa000_0000, Some(1), 0),
            ins(Opcode::PushShort, Type::Short, Type::Real, -4, 0, None, 0),
            ins(Opcode::Compare, Type::Int, Type::Variable, 0, 0, None, 4),
            ins(Opcode::BranchFalse, Type::Real, Type::Real, 0, 0, None, 0), // 5 -> 16 (exit)
            // 6: with (lb)
            ins(Opcode::PushLocal, Type::Variable, Type::Real, -7, 0xa000_0000, Some(1), 0),
            ins(Opcode::Conv, Type::Variable, Type::Int, 0, 0, None, 0),
            ins(Opcode::WithEnter, Type::Real, Type::Real, 0, 0, None, 0),   // 8 -> 16 (after with)
            // 9: other.visited = other.visited + 1
            ins(Opcode::Push, Type::Variable, Type::Real, -2, 0xa000_0000, Some(3), 0),
            ins(Opcode::PushShort, Type::Short, Type::Real, 1, 0, None, 0),
            ins(Opcode::Add, Type::Int, Type::Variable, 0, 0, None, 0),
            ins(Opcode::Store, Type::Variable, Type::Variable, -2, 0xa000_0000, Some(3), 0),
            // 13: lb = self.previous_bullet
            ins(Opcode::Push, Type::Variable, Type::Real, -1, 0xa000_0000, Some(2), 0),
            ins(Opcode::Store, Type::Variable, Type::Variable, -7, 0xa000_0000, Some(1), 0),
            // 15: WithNext -> 9; 16: Branch -> 2
            ins(Opcode::WithNext, Type::Real, Type::Real, 0, 0, None, 0),    // 15 -> 9
            ins(Opcode::Branch, Type::Real, Type::Real, 0, 0, None, 0),      // 16 -> 2
            // 17: Exit
            ins(Opcode::Exit, Type::Real, Type::Real, 0, 0, None, 0),
        ];
        instructions[5].target = Some(17);
        instructions[8].target = Some(16);
        instructions[15].target = Some(9);
        instructions[16].target = Some(2);

        vm.program.bodies.push(Body { instructions });
        vm.program.codes.push(Code {
            name: Arc::from("ufohat_draw_loop_test"),
            locals: 1,
            arguments: 0,
            offset: 0,
            byte_len: 0,
            body: 0,
            entry: 0,
            fast_locals: 0,
        });

        vm.reset_budget();
        vm.run_code(0, Context::instance(owner), vec![], 0).unwrap();
        assert_eq!(
            vm.world
                .instances
                .get(&owner)
                .unwrap()
                .vars
                .get("visited")
                .unwrap()
                .integer(),
            1
        );
    }
