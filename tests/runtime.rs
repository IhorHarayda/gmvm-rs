#[path = "../examples/support/mod.rs"]
mod support;

use gmvm::{Program, Value, Vm};

#[test]
fn archive_bytecode_variants_and_calls() {
    for version in 13..=17 {
        let bytes = support::demo(version);
        let mut vm = Vm::new(Program::read(&bytes).unwrap());
        assert_eq!(vm.program.info.bytecode, version);
        assert!(matches!(
            vm.execute_named("call_mix", vec![]).unwrap(),
            Value::Int(7)
        ));
        assert!(matches!(
            vm.execute_named("sum", vec![]).unwrap(),
            Value::Int(6)
        ));
        assert!(matches!(
            vm.execute_named("array", vec![]).unwrap(),
            Value::Int(77)
        ));
        assert!(matches!(
            vm.execute_named("ret_big", vec![]).unwrap(),
            Value::Long(9_007_199_254_740_993)
        ));
        assert_eq!(vm.execute_named("signed_mod", vec![]).unwrap().id(), -1);
        assert_eq!(vm.execute_named("real_div", vec![]).unwrap().real(), 4.0);
        if version == 17 {
            assert!(matches!(
                vm.execute_named("gml_GlobalScript_modern", vec![]).unwrap(),
                Value::Undefined
            ));
            assert!(matches!(
                vm.execute_named("modern_child", vec![]).unwrap(),
                Value::Int(257)
            ));
            assert!(matches!(
                vm.execute_named("call_modern", vec![]).unwrap(),
                Value::Int(257)
            ));
        }
    }
}

#[test]
fn room_start_events_keyboard_and_pixels() {
    let bytes = support::demo(17);
    let mut vm = Vm::read_game(&bytes).unwrap();
    vm.start_game().unwrap();
    assert_eq!(vm.globals["ticks"].id(), 0);
    vm.tick().unwrap();
    let first = vm.frame().unwrap();
    assert_eq!(first.dimensions(), (192, 96));
    let pixel = |image: &gmvm::graphics::Canvas, x: usize| -> [u8; 4] {
        let offset = (40 * 192 + x) * 4;
        image.pixels()[offset..offset + 4].try_into().unwrap()
    };
    assert_eq!(pixel(first, 24), [0x4b, 0xa5, 0xf0, 255]);
    vm.key(39, true);
    vm.tick().unwrap();
    let second = vm.frame().unwrap();
    assert_eq!(pixel(second, 24), [0x15, 0x1b, 0x24, 255]);
    assert_eq!(pixel(second, 26), [0x4b, 0xa5, 0xf0, 255]);
    assert_eq!(vm.globals["ticks"].id(), 2);
    assert_eq!(vm.execute_named("with_demo", vec![]).unwrap().id(), 12);
}

#[test]
fn malformed_archives_and_runaway_code_report_errors() {
    let bytes = support::demo(17);
    assert!(Program::read(&bytes[..bytes.len() - 1]).is_err());
    let mut wrong_magic = bytes.clone();
    wrong_magic[..4].copy_from_slice(b"RIFF");
    assert!(Program::read(&wrong_magic).is_err());
    let mut vm = Vm::new(Program::read(&bytes).unwrap());
    vm.instruction_limit = 32;
    assert!(
        vm.execute_named("endless", vec![])
            .unwrap_err()
            .to_string()
            .contains("instruction budget")
    );
    assert_eq!(vm.execute_named("call_mix", vec![]).unwrap().id(), 7);
}

#[test]
fn destruction_keeps_the_current_event_receiver_until_return() {
    let mut vm = Vm::read_game(&support::demo(17)).unwrap();
    vm.start_game().unwrap();
    assert_eq!(vm.execute_named("destroy_demo", vec![]).unwrap().id(), 24);
    assert_eq!(vm.execute_named("with_demo", vec![]).unwrap().id(), 0);
}

#[test]
fn game_change_reads_an_included_vm_archive() {
    struct Directory(std::path::PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let tmp = std::env::temp_dir().join(format!("gmvm-transition-{}", std::process::id()));
    std::fs::create_dir(&tmp).unwrap();
    let tmp = Directory(tmp);
    let child = tmp.0.join("child");
    std::fs::create_dir(&child).unwrap();
    let bytes = support::demo(17);
    std::fs::write(child.join("child build.win"), &bytes).unwrap();
    let mut vm = Vm::read_game(&bytes).unwrap();
    vm.set_game_directory(tmp.0.clone());
    vm.start_game().unwrap();
    vm.tick().unwrap();
    assert_eq!(vm.globals["ticks"].id(), 1);
    vm.execute_named("change_demo", vec![]).unwrap();
    assert!(!vm.ended());
    vm.tick().unwrap();
    assert_eq!(vm.globals["ticks"].id(), 0);
    vm.tick().unwrap();
    assert_eq!(vm.globals["ticks"].id(), 1);
}
