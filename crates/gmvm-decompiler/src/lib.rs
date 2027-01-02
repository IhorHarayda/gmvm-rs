#![recursion_limit = "256"]

pub mod assets;
pub mod ast;
pub mod decompile;
pub mod export;
pub mod printer;
pub mod resolver;

use assets::AssetIndex;
use gmvm_core::archive::Archive;
use gmvm_core::program::Program;
use gmvm_core::{Error, Result};
use resolver::ScriptParamHints;
use std::path::{Path, PathBuf};

/// Target platform profile for GameMaker LTS 2026 project generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetPlatform {
    /// Native cross-platform target (Windows / macOS / Linux / Android).
    Universal,
    /// Dedicated HTML5 browser target (WebGL 1.0 / WebAudio workarounds).
    Html5,
    /// Native Linux-specific target.
    Linux,
}

impl TargetPlatform {
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "universal" | "native" | "desktop" | "android" => Ok(Self::Universal),
            "html5" | "web" | "browser" => Ok(Self::Html5),
            "linux" => Ok(Self::Linux),
            other => Err(Error::new(format!(
                "unknown target platform '{other}' (expected: universal, html5, or linux)"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Universal => "universal",
            Self::Html5 => "html5",
            Self::Linux => "linux",
        }
    }
}

/// Configuration for `gmvm decompile`.
#[derive(Clone, Debug)]
pub struct DecompileOptions {
    pub output_dir: PathBuf,
    pub target: TargetPlatform,
    pub mus_dir: Option<PathBuf>,
    pub only_code: Option<String>,
    pub project_name: Option<String>,
}

/// Summary statistics returned after decompilation.
#[derive(Clone, Debug, Default)]
pub struct DecompileReport {
    pub total_codes: usize,
    pub decompiled_codes: usize,
    pub failed_codes: usize,
    pub total_lines: usize,
    pub output_dir: PathBuf,
}

/// Decompiles a single `CODE` entry by index into formatted GML source.
pub fn decompile_code_to_string(
    program: &Program,
    assets: &AssetIndex,
    code_id: usize,
    target: TargetPlatform,
) -> Result<String> {
    decompile_code_to_string_with_hints(program, assets, code_id, target, None)
}

/// Decompiles a single `CODE` entry using optional inter-procedural script parameter hints.
pub fn decompile_code_to_string_with_hints(
    program: &Program,
    assets: &AssetIndex,
    code_id: usize,
    target: TargetPlatform,
    hints: Option<&ScriptParamHints>,
) -> Result<String> {
    let stmts = decompile::decompile_code(program, assets, code_id)?;
    let resolved = resolver::resolve_and_transform_with_hints(stmts, assets, target, hints);
    Ok(printer::print_gml(&resolved))
}

/// Main entry point for `gmvm decompile`.
pub fn decompile_file(data_path: &Path, options: &DecompileOptions) -> Result<DecompileReport> {
    let bytes = std::fs::read(data_path)
        .map_err(|err| Error::new(format!("{}: {err}", data_path.display())))?;
    let archive = Archive::parse(&bytes)?;
    let program = Program::parse(&archive)?;
    let assets = AssetIndex::parse(&archive, &program)?;

    // Single-script inspection mode (`--only-code <name>`)
    if let Some(code_name) = options.only_code.as_deref() {
        let cid = if let Some(raw) = code_name.strip_prefix('#') {
            raw.parse::<usize>()
                .map_err(|_| Error::new(format!("invalid code id {code_name}")))?
        } else {
            program
                .code_id(code_name)
                .ok_or_else(|| Error::new(format!("unknown code entry {code_name}")))?
        };
        let hints = ScriptParamHints::infer_from_program(&program, &assets);
        let gml = decompile_code_to_string_with_hints(
            &program,
            &assets,
            cid,
            options.target,
            Some(&hints),
        )?;
        print!("{gml}");
        return Ok(DecompileReport {
            total_codes: 1,
            decompiled_codes: 1,
            failed_codes: 0,
            total_lines: gml.lines().count(),
            output_dir: options.output_dir.clone(),
        });
    }

    // Export complete GameMaker LTS 2026 project (.yyp, .yy, PNG, WAV/OGG, GML, shaders, options, datafiles)
    export::export_gm_project(data_path, &archive, &program, &assets, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{AssetIndex, AssetKind};
    use crate::ast::*;
    use gmvm_core::value::FxHashMap;
    use std::sync::Arc;

    fn dummy_assets() -> AssetIndex {
        let mut objects: Vec<Arc<str>> = (0..15).map(|i| Arc::from(format!("obj_{i}"))).collect();
        objects[0] = Arc::from("obj_zero");
        objects[1] = Arc::from("obj_player");
        objects[12] = Arc::from("obj_boss");
        AssetIndex {
            objects,
            sprites: vec![Arc::from("spr_zero"), Arc::from("spr_hero")],
            sounds: vec![Arc::from("snd_zero"), Arc::from("snd_hit")],
            rooms: vec![Arc::from("rm_zero"), Arc::from("rm_start")],
            backgrounds: vec![],
            paths: vec![],
            scripts: vec![],
            fonts: vec![],
            timelines: vec![],
            shaders: vec![],
            sequences: vec![],
            anim_curves: vec![],
            particle_systems: vec![],
            instance_names: {
                let mut m = FxHashMap::default();
                m.insert(100_001, Arc::from("inst_000186A1"));
                m
            },
            object_depths: vec![0; 15],
            code_ranges: vec![],
            code_parents: vec![],
        }
    }

    #[test]
    fn target_platform_parses_three_modes() {
        assert_eq!(
            TargetPlatform::parse("universal").unwrap(),
            TargetPlatform::Universal
        );
        assert_eq!(
            TargetPlatform::parse("html5").unwrap(),
            TargetPlatform::Html5
        );
        assert_eq!(
            TargetPlatform::parse("linux").unwrap(),
            TargetPlatform::Linux
        );
        assert!(TargetPlatform::parse("unknown_os").is_err());
    }

    #[test]
    fn resolver_applies_lts2026_rules_and_avoids_zero_asset_bug() {
        let assets = dummy_assets();
        let stmts = vec![
            // sprite_index = 0 must NOT become spr_zero!
            Stmt::Assign {
                target: VarRef::Simple {
                    scope: Scope::Implicit,
                    name: "sprite_index".into(),
                },
                op: AssignOp::Assign,
                value: Expr::Int(0),
            },
            // sprite_index = 1 SHOULD become spr_hero
            Stmt::Assign {
                target: VarRef::Simple {
                    scope: Scope::Implicit,
                    name: "sprite_index".into(),
                },
                op: AssignOp::Assign,
                value: Expr::Int(1),
            },
            // room + 2 -> room_next(room_next(room))
            Stmt::Expr(Expr::Call {
                name: "room_goto".into(),
                args: vec![Expr::Binary {
                    op: BinOp::Add,
                    left: Box::new(Expr::Var(VarRef::Simple {
                        scope: Scope::Implicit,
                        name: "room".into(),
                    })),
                    right: Box::new(Expr::Int(2)),
                }],
            }),
            // object_set_persistent(id, true) -> persistent = true
            Stmt::Expr(Expr::Call {
                name: "object_set_persistent".into(),
                args: vec![
                    Expr::Var(VarRef::Simple {
                        scope: Scope::Implicit,
                        name: "id".into(),
                    }),
                    Expr::Bool(true),
                ],
            }),
            // sprite_delete(s) -> if (sprite_exists(s)) { sprite_delete(s); }
            Stmt::Expr(Expr::Call {
                name: "sprite_delete".into(),
                args: vec![Expr::Var(VarRef::Simple {
                    scope: Scope::Local,
                    name: "s".into(),
                })],
            }),
            // raw instance ID 100001 -> inst_000186A1
            Stmt::With {
                target: Expr::Int(100_001),
                body: vec![],
            },
            // Windows-only borderless fullscreen API stubbed on Linux/Universal
            Stmt::Expr(Expr::Call {
                name: "window_enable_borderless_fullscreen".into(),
                args: vec![Expr::Bool(true)],
            }),
            Stmt::Assign {
                target: VarRef::Simple {
                    scope: Scope::Local,
                    name: "bf".into(),
                },
                op: AssignOp::Assign,
                value: Expr::Call {
                    name: "window_get_borderless_fullscreen".into(),
                    args: vec![],
                },
            },
            // Guarded object-holder variable: controller = 12 resolves, controller = 1 stays numeric
            Stmt::Assign {
                target: VarRef::Simple {
                    scope: Scope::Local,
                    name: "controller".into(),
                },
                op: AssignOp::Assign,
                value: Expr::Int(12),
            },
            Stmt::Assign {
                target: VarRef::Simple {
                    scope: Scope::Local,
                    name: "creator".into(),
                },
                op: AssignOp::Assign,
                value: Expr::Int(1),
            },
        ];
        let out = resolver::resolve_and_transform(stmts, &assets, TargetPlatform::Linux);
        let gml = printer::print_gml(&out);
        assert!(
            gml.contains("sprite_index = 0;"),
            "0 must stay 0, got:\n{gml}"
        );
        assert!(
            gml.contains("sprite_index = spr_hero;"),
            "1 must resolve to spr_hero, got:\n{gml}"
        );
        assert!(
            gml.contains("room_goto(room_next(room_next(room)));"),
            "room + 2 failed:\n{gml}"
        );
        assert!(
            gml.contains("persistent = true;"),
            "object_set_persistent failed:\n{gml}"
        );
        assert!(
            gml.contains("if (sprite_exists(s))"),
            "sprite_delete guard failed:\n{gml}"
        );
        assert!(
            gml.contains("with (inst_000186A1)"),
            "raw instance ID failed:\n{gml}"
        );
        assert!(
            !gml.contains("window_enable_borderless_fullscreen("),
            "borderless enable should be stubbed on Linux:\n{gml}"
        );
        assert!(
            gml.contains("bf = false;"),
            "borderless get should be false on Linux:\n{gml}"
        );
        assert!(
            gml.contains("controller = obj_boss;"),
            "controller = 12 should resolve:\n{gml}"
        );
        assert!(
            gml.contains("creator = 1;"),
            "creator = 1 (< 10) must stay numeric:\n{gml}"
        );
    }

    #[test]
    fn interprocedural_script_param_hints_infer_and_respect_poison() {
        let assets = dummy_assets();
        // Custom user script `my_spawn(x, y, obj)` -> calls `instance_create(argument0, argument1, argument2)`
        // Transitive wrapper `my_spawn_boss(obj)` -> calls `my_spawn(0, 0, argument0)`
        // Numeric script `my_math(n)` -> does `argument0 + 1` AND `instance_exists(argument0)` -> poisoned!
        let units = vec![
            (
                "my_spawn".to_string(),
                vec![],
                vec![Stmt::Expr(Expr::Call {
                    name: "instance_create".into(),
                    args: vec![
                        Expr::Var(VarRef::Simple {
                            scope: Scope::Arg,
                            name: "argument0".into(),
                        }),
                        Expr::Var(VarRef::Simple {
                            scope: Scope::Arg,
                            name: "argument1".into(),
                        }),
                        Expr::Var(VarRef::Simple {
                            scope: Scope::Arg,
                            name: "argument2".into(),
                        }),
                    ],
                })],
            ),
            (
                "my_spawn_boss".to_string(),
                vec!["target_obj".to_string()],
                vec![Stmt::Expr(Expr::Call {
                    name: "my_spawn".into(),
                    args: vec![
                        Expr::Int(0),
                        Expr::Int(0),
                        Expr::Var(VarRef::Simple {
                            scope: Scope::Local,
                            name: "target_obj".into(),
                        }),
                    ],
                })],
            ),
            (
                "my_math".to_string(),
                vec![],
                vec![
                    Stmt::Expr(Expr::Binary {
                        op: BinOp::Add,
                        left: Box::new(Expr::Var(VarRef::Simple {
                            scope: Scope::Arg,
                            name: "argument0".into(),
                        })),
                        right: Box::new(Expr::Int(1)),
                    }),
                    Stmt::Expr(Expr::Call {
                        name: "instance_exists".into(),
                        args: vec![Expr::Var(VarRef::Simple {
                            scope: Scope::Arg,
                            name: "argument0".into(),
                        })],
                    }),
                ],
            ),
        ];

        let hints = ScriptParamHints::infer_from_units(&units);
        assert_eq!(hints.get("my_spawn", 2), Some(AssetKind::Object));
        assert_eq!(hints.get("my_spawn_boss", 0), Some(AssetKind::Object));
        assert_eq!(hints.get("my_math", 0), None);

        let caller = vec![
            Stmt::Expr(Expr::Call {
                name: "my_spawn_boss".into(),
                args: vec![Expr::Int(12)],
            }),
            Stmt::Expr(Expr::Call {
                name: "my_math".into(),
                args: vec![Expr::Int(12)],
            }),
        ];
        let out = resolver::resolve_and_transform_with_hints(
            caller,
            &assets,
            TargetPlatform::Linux,
            Some(&hints),
        );
        let gml = printer::print_gml(&out);
        assert!(
            gml.contains("my_spawn_boss(obj_boss);"),
            "2-hop inferred object param failed:\n{gml}"
        );
        assert!(
            gml.contains("my_math(12);"),
            "poisoned numeric param must stay 12:\n{gml}"
        );
    }
}
