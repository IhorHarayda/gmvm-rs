use gmvm::{Error, Program, Result, Value, Vm};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const USAGE: &str = "\
gmvm-rs — GameMaker VM runtime & toolkit

Usage:
  gmvm <data.win|dir> [play-opts]      Launch a game directly (shortcut for 'gmvm play')
  gmvm ui [path]                       Open native Material Design 3 launcher & toolkit
  gmvm overlay [--title T] [--room R]  Open right-docked in-game side overlay (F1)
  gmvm play <data.win|dir> [opts]      Play in a desktop window (hotkeys + F1 side overlay)
  gmvm serve [dir|data.win] [opts]     Built-in WebAssembly server with auto-load & chapter switcher
  gmvm pack <dir> [-o game.zip]        Pack clean .zip for Web player (skips .exe/.dll)
  gmvm saves [to-pc|to-web] [opts]     Convert saves between Web JSON and PC folders
  gmvm decompile <archive> -out <dir>  Decompile GML to GameMaker LTS 2026 project (.yyp)
  gmvm run <data.win|dir> [opts]       Headless runner for tests, replays, and frame dumps
  gmvm info|disasm|call <archive> ...  Inspect archive chunks, bytecode, or call a script

Run 'gmvm <command> --help' for options and examples (play, serve, pack, saves, decompile, run).
";

const PLAY_HELP: &str = "\
Usage:
  gmvm [play] <data.win|dir> [options] [-- game-args]

Options:
  -f, --fullscreen         Start in fullscreen mode
  --scale <N>              Integer pixel-perfect window scale (e.g. 2)
  --volume <0.0..1.0|N%>   Master audio volume (default: 1.0)
  --mute                   Start muted
  --save-dir <dir>         Override save directory (useful for clean test slots)
  --no-overlay             Disable launching the native F1 side overlay
  --frames <N>             Stop automatically after N frames
  --trace / --budget <N>   VM debug tracing / per-frame instruction budget

Default hotkeys (rebindable live via F1 side overlay or ~/.config/gmvm/hotkeys.json):
  F1   Native side overlay (Tools / Hotkeys / Settings)    F8   Mute / unmute audio
  F2   Pause / resume                             F11  Toggle fullscreen
  F3   FPS & speed HUD overlay                    F12  Save PNG screenshot
  Tab  Hold for 4x fast-forward
";

const SERVE_HELP: &str = "\
Usage:
  gmvm serve [dir|data.win] [options]

Options:
  -p, --port <PORT>        HTTP port (default: 8080)
  --host <ADDR>            Bind address (default: 0.0.0.0)
  --web-dir <dir>          Path to web/ folder (auto-detected by default)

Examples:
  gmvm serve ./DELTARUNE --port 8080
  gmvm serve ./data.win
";

const PACK_HELP: &str = "\
Usage:
  gmvm pack <game_dir> [-o, -out, --out <output.zip>]

Packs data.win / game.unx / game.ios, audiogroup*.dat, mus/, lang/, and chapter
folders into a clean .zip for the Web player, automatically skipping .exe/.dll/junk.

Examples:
  gmvm pack ./DELTARUNE -o deltarune.zip
";

const DECOMPILE_HELP: &str = "\
Usage:
  gmvm decompile <data.win|game.unx|game.ios> -out <dir> [options]

Options:
  -o, -out, --out <dir>     Output directory for GameMaker LTS 2026 project (.yyp/.yy)
  -t, --target <platform>   universal (default), html5, or linux
  --mus <dir>               Optional external mus/ folder to copy into datafiles/mus/
  --name <ProjectName>      Override exported .yyp project name
  --only-code <name|#id>    Decompile a single script/event and print GML to stdout

Examples:
  gmvm decompile data.win -out ./exported -t universal
  gmvm decompile game.unx -out ./exported -t html5 --mus ./mus --name DELTARUNE_Ch4
";

const SAVES_HELP: &str = "\
Usage:
  gmvm saves [to-pc|to-web] [input] [options]

Options:
  to-pc <backup.json>       Web JSON -> PC saves under <out>/<GameName>/ (auto for .json)
  to-web [save_dir]         PC saves -> Web JSON (omitting save_dir uses runner default root)
  -o, -out, --out <path>    Output directory (to-pc) or JSON file path (to-web)
  -i, --install             Install converted PC saves directly into runner default save dir
  -g, --game <Name>         Game subfolder/namespace (e.g. DELTARUNE)
  -y, --yes                 Overwrite existing files without prompting
  --skip-existing           Keep existing files without overwriting
  --list                    List game save folders in the runner default save directory

Examples:
  gmvm saves gmvm-saves.json -i
  gmvm saves to-web --game DELTARUNE -out deltarune-web.json
  gmvm saves to-web
  gmvm saves --list
";

const RUN_HELP: &str = "\
Usage:
  gmvm run <data.win|dir> [options] [-- game-args]

Options:
  --frames <N>              Frames to execute (default: 60)
  --input <keys.txt>        Replay input script (FRAME KEY down|up)
  -o, --output <frame.png>  Save final frame as PNG
  --dump <DIR:EVERY>        Dump PNG frames every N ticks
  --watch <OBJ:v1,v2[@N]>   Log instance variables every N ticks
  --profile / --profile-after <N>
  --trace / --budget <N>
";

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gmvm: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn is_known_command(cmd: &str) -> bool {
    matches!(
        cmd,
        "info"
            | "disasm"
            | "call"
            | "run"
            | "play"
            | "decompile"
            | "saves"
            | "pack"
            | "serve"
            | "ui"
            | "launcher"
            | "overlay"
            | "help"
            | "--help"
            | "-h"
            | "--version"
    )
}

fn looks_like_game_path(arg: &str) -> bool {
    let p = Path::new(arg);
    if p.exists() {
        return true;
    }
    let low = arg.to_ascii_lowercase();
    low.ends_with(".win")
        || low.ends_with(".unx")
        || low.ends_with(".ios")
        || low.ends_with(".droid")
}

fn resolve_game_archive(path: &Path) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if !path.is_dir() {
        return Err(Error::new(format!("path not found: {}", path.display())));
    }
    let preferred = ["data.win", "game.unx", "game.ios", "game.droid"];
    let mut top_files = Vec::new();
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_file() {
            top_files.push(p);
        } else if p.is_dir() {
            subdirs.push(p);
        }
    }
    for name in preferred {
        if let Some(found) = top_files.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        }) {
            return Ok(found.clone());
        }
    }
    for rel in ["assets/game.unx", "Contents/Resources/game.ios"] {
        let candidate = path.join(rel);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    subdirs.sort();
    let mut sub_found = Vec::new();
    for sub in subdirs {
        for name in preferred {
            let candidate = sub.join(name);
            if candidate.is_file() {
                sub_found.push(candidate);
                break;
            }
        }
    }
    if sub_found.len() == 1 {
        return Ok(sub_found.remove(0));
    }
    if sub_found.len() > 1 {
        let list = sub_found
            .iter()
            .map(|p| format!("  {}", p.display()))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(Error::new(format!(
            "multiple game archives found in {} — specify one:\n{list}",
            path.display()
        )));
    }
    Err(Error::new(format!(
        "no data.win / game.unx / game.ios found in {}",
        path.display()
    )))
}

#[cfg(any(feature = "window", feature = "ui"))]
fn find_archive_in_dir_direct(dir: &Path) -> Option<PathBuf> {
    const PREFERRED: &[&str] = &["data.win", "game.unx", "game.ios", "game.droid"];
    for name in PREFERRED {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let mut found = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                let low = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if low.ends_with(".win")
                    || low.ends_with(".unx")
                    || low.ends_with(".ios")
                    || low.ends_with(".droid")
                {
                    found.push(p);
                }
            }
        }
    }
    (found.len() == 1).then(|| found.remove(0))
}

#[cfg(any(feature = "window", feature = "ui"))]
fn discover_adjacent_game_archive() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            if let Some(found) = find_archive_in_dir_direct(exe_dir) {
                return Some(found);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(found) = find_archive_in_dir_direct(&cwd) {
            return Some(found);
        }
    }
    None
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let raw_first = match args.next() {
        Some(arg) => arg,
        None => {
            #[cfg(any(feature = "window", feature = "ui"))]
            if let Some(archive) = discover_adjacent_game_archive() {
                archive.to_string_lossy().into_owned()
            } else {
                #[cfg(feature = "ui")]
                {
                    "ui".into()
                }
                #[cfg(not(feature = "ui"))]
                {
                    "help".into()
                }
            }
            #[cfg(not(any(feature = "window", feature = "ui")))]
            {
                "help".into()
            }
        }
    };

    if matches!(raw_first.as_str(), "--help" | "-h" | "help") {
        if let Some(topic) = args.next() {
            print_topic_help(&topic);
        } else {
            print!("{USAGE}");
        }
        return Ok(());
    }
    if raw_first == "--version" {
        println!("gmvm {} (stable release)", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // Direct launch shortcut: `gmvm /path/to/data.win` or `gmvm /path/to/DELTARUNE/`
    let (command, preloaded_first_arg) =
        if !is_known_command(&raw_first) && looks_like_game_path(&raw_first) {
            ("play".to_string(), Some(raw_first))
        } else {
            (raw_first, None)
        };

    match command.as_str() {
        "saves" => return run_saves_command(args),
        "pack" => return run_pack_command(args),
        "serve" => return run_serve_command(args),
        "ui" | "launcher" => return run_ui_command(args),
        "overlay" => return run_overlay_command(args),
        _ => {}
    }

    let first_arg = match preloaded_first_arg {
        Some(a) => a,
        None => args.next().ok_or_else(|| Error::new(USAGE))?,
    };
    if matches!(first_arg.as_str(), "--help" | "-h" | "help") {
        print_topic_help(&command);
        return Ok(());
    }

    let raw_path = PathBuf::from(first_arg);
    let code = if matches!(command.as_str(), "disasm" | "call") {
        Some(args.next().ok_or_else(|| Error::new(USAGE))?)
    } else {
        None
    };

    let mut options = Options::default();
    let mut values = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print_topic_help(&command);
                return Ok(());
            }
            "--trace" if matches!(command.as_str(), "run" | "play" | "call") => {
                options.trace = true
            }
            "--profile" if command == "run" => {
                options.profile = Some(0);
            }
            "--profile-after" if command == "run" => {
                options.profile = Some(number(&mut args, "--profile-after")?);
            }
            "--frames" if matches!(command.as_str(), "run" | "play") => {
                options.frames = Some(number(&mut args, "--frames")?)
            }
            "--budget" if matches!(command.as_str(), "run" | "play" | "call") => {
                options.budget = Some(number(&mut args, "--budget")?)
            }
            "-f" | "--fullscreen" if command == "play" => {
                options.fullscreen = true;
            }
            "--scale" if command == "play" => {
                let s = number(&mut args, "--scale")?;
                if s == 0 || s > 16 {
                    return Err(Error::new("--scale must be between 1 and 16"));
                }
                options.scale = Some(s as u32);
            }
            "--volume" if command == "play" => {
                let raw = args.next().ok_or_else(|| {
                    Error::new("--volume requires a number (0.0..1.0 or 0..100%)")
                })?;
                options.volume = Some(parse_volume(&raw)?);
            }
            "--mute" if command == "play" => {
                options.mute = true;
            }
            "--save-dir" if matches!(command.as_str(), "play" | "run") => {
                options.save_dir = Some(
                    args.next()
                        .ok_or_else(|| Error::new("--save-dir requires a directory path"))?
                        .into(),
                );
            }
            "--no-overlay" if command == "play" => {
                options.no_overlay = true;
            }
            "--input" if command == "run" => {
                options.input = Some(
                    args.next()
                        .ok_or_else(|| Error::new("missing input replay path"))?
                        .into(),
                );
            }
            "--output" | "-o" | "--out" | "-out"
                if matches!(command.as_str(), "run" | "decompile") =>
            {
                options.output = Some(
                    args.next()
                        .ok_or_else(|| Error::new("missing output path"))?
                        .into(),
                )
            }
            "--dump" if command == "run" => {
                let spec = args
                    .next()
                    .ok_or_else(|| Error::new("--dump requires DIR:EVERY"))?;
                let (dir, every) = spec
                    .rsplit_once(':')
                    .and_then(|(d, n)| Some((d.to_string(), n.parse::<u64>().ok()?)))
                    .filter(|(_, n)| *n > 0)
                    .ok_or_else(|| Error::new("--dump requires DIR:EVERY"))?;
                options.dump = Some((dir.into(), every));
            }
            "--watch" if command == "run" => {
                let spec = args
                    .next()
                    .ok_or_else(|| Error::new("--watch requires OBJ:var,var[@EVERY]"))?;
                let (spec, every) = match spec.rsplit_once('@') {
                    Some((s, n)) => (s.to_string(), n.parse().unwrap_or(1)),
                    None => (spec, 1),
                };
                let (obj, vars) = spec
                    .split_once(':')
                    .ok_or_else(|| Error::new("--watch requires OBJ:var,var"))?;
                options.watch.push((
                    obj.to_string(),
                    vars.split(',').map(str::to_string).collect(),
                    every,
                ));
            }
            "-t" | "--target" if command == "decompile" => {
                options.target = Some(args.next().ok_or_else(|| {
                    Error::new("-t/--target requires universal, html5, or linux")
                })?);
            }
            "--mus" if command == "decompile" => {
                options.mus_dir = Some(
                    args.next()
                        .ok_or_else(|| Error::new("--mus requires a directory path"))?
                        .into(),
                );
            }
            "--only-code" if command == "decompile" => {
                options.only_code = Some(
                    args.next()
                        .ok_or_else(|| Error::new("--only-code requires a code name or #id"))?,
                );
            }
            "--name" if command == "decompile" => {
                options.project_name = Some(
                    args.next()
                        .ok_or_else(|| Error::new("--name requires a project name"))?,
                );
            }
            "--" if command == "call" => {
                values.extend(args.map(parse_value));
                break;
            }
            "--" if matches!(command.as_str(), "run" | "play") => {
                options.launch_args.extend(args);
                break;
            }
            _ if command == "call" => values.push(parse_value(arg)),
            _ => {
                return Err(Error::new(format!(
                    "unknown option {arg}\nRun 'gmvm {command} --help' for options."
                )));
            }
        }
    }

    let path = resolve_game_archive(&raw_path)?;

    if command == "decompile" {
        let out_dir = options
            .output
            .unwrap_or_else(|| PathBuf::from("decompiled_project"));
        let target = match options.target.as_deref() {
            Some(t) => gmvm::decompiler::TargetPlatform::parse(t)?,
            None => gmvm::decompiler::TargetPlatform::Universal,
        };
        let dec_opts = gmvm::decompiler::DecompileOptions {
            output_dir: out_dir,
            target,
            mus_dir: options.mus_dir,
            only_code: options.only_code,
            project_name: options.project_name,
        };
        let report = gmvm::decompiler::decompile_file(&path, &dec_opts)?;
        if dec_opts.only_code.is_none() {
            println!(
                "Decompiled {}/{} code entries ({} lines, {} failed) [target={}] -> {}",
                report.decompiled_codes,
                report.total_codes,
                report.total_lines,
                report.failed_codes,
                target.as_str(),
                report.output_dir.display()
            );
        }
        return Ok(());
    }

    let bytes =
        std::fs::read(&path).map_err(|err| Error::new(format!("{}: {err}", path.display())))?;
    match command.as_str() {
        "info" => show_info(&Program::read(&bytes)?),
        "disasm" => {
            let program = Program::read(&bytes)?;
            let id = code_id(&program, code.as_deref().unwrap())?;
            for ins in program.instructions(id).unwrap() {
                println!(
                    "{:#010x} {:<13} {:?}/{:?} imm={:<6} operand={:#010x} {}",
                    ins.address,
                    format!("{:?}", ins.opcode),
                    ins.first,
                    ins.second,
                    ins.immediate,
                    ins.operand,
                    program.symbol_name(ins).unwrap_or("")
                );
            }
        }
        "call" | "run" | "play" => {
            let mut vm = Vm::read_game(&bytes)?;
            match path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
                .as_deref()
            {
                Some("ios") => vm.set_target_os(1),   // os_macosx
                Some("unx") => vm.set_target_os(6),   // os_linux
                Some("droid") => vm.set_target_os(4), // os_android
                _ => {}
            }
            apply_options(&mut vm, &options);
            vm.set_game_directory(
                path.parent()
                    .filter(|dir| !dir.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf(),
            );
            if let Some(save_dir) = options.save_dir.clone() {
                vm.set_save_directory(save_dir);
            }
            vm.set_launch_args(std::mem::take(&mut options.launch_args));
            match command.as_str() {
                "call" => {
                    let id = code_id(&vm.program, code.as_deref().unwrap())?;
                    let result = vm.run_initializers().and_then(|_| vm.execute(id, values));
                    print_log(&mut vm);
                    println!("{}", result?);
                }
                "run" => run_headless(vm, options)?,
                _ => {
                    let play_opts = PlayOptions {
                        frames: options.frames,
                        fullscreen: options.fullscreen,
                        scale: options.scale,
                        volume: if options.mute {
                            0.0
                        } else {
                            options.volume.unwrap_or(1.0)
                        },
                        no_overlay: options.no_overlay,
                    };
                    play(vm, play_opts)?;
                }
            }
        }
        _ => return Err(Error::new(USAGE)),
    }
    Ok(())
}

fn print_topic_help(topic: &str) {
    match topic {
        "play" => print!("{PLAY_HELP}"),
        "serve" => print!("{SERVE_HELP}"),
        "pack" => print!("{PACK_HELP}"),
        "decompile" => print!("{DECOMPILE_HELP}"),
        "saves" => print!("{SAVES_HELP}"),
        "run" => print!("{RUN_HELP}"),
        _ => print!("{USAGE}"),
    }
}

fn parse_volume(raw: &str) -> Result<f32> {
    let trimmed = raw.trim();
    if let Some(pct) = trimmed.strip_suffix('%') {
        let v: f32 = pct
            .trim()
            .parse()
            .map_err(|_| Error::new(format!("invalid --volume '{raw}'")))?;
        return Ok((v / 100.0).clamp(0.0, 2.0));
    }
    let v: f32 = trimmed
        .parse()
        .map_err(|_| Error::new(format!("invalid --volume '{raw}'")))?;
    if v > 1.0 && v <= 100.0 {
        Ok((v / 100.0).clamp(0.0, 2.0))
    } else {
        Ok(v.clamp(0.0, 2.0))
    }
}

#[derive(Default)]
struct Options {
    trace: bool,
    profile: Option<u64>,
    frames: Option<u64>,
    budget: Option<u64>,
    output: Option<PathBuf>,
    input: Option<PathBuf>,
    dump: Option<(PathBuf, u64)>,
    watch: Vec<(String, Vec<String>, u64)>,
    launch_args: Vec<String>,
    target: Option<String>,
    mus_dir: Option<PathBuf>,
    only_code: Option<String>,
    project_name: Option<String>,
    fullscreen: bool,
    scale: Option<u32>,
    volume: Option<f32>,
    mute: bool,
    save_dir: Option<PathBuf>,
    no_overlay: bool,
}

#[allow(dead_code)]
struct PlayOptions {
    frames: Option<u64>,
    fullscreen: bool,
    scale: Option<u32>,
    volume: f32,
    no_overlay: bool,
}

fn run_headless(mut vm: Vm, options: Options) -> Result<()> {
    let mut input = options
        .input
        .as_deref()
        .map(read_input)
        .transpose()?
        .unwrap_or_default();
    start(&mut vm)?;
    let mut frames = 0;
    if options.profile == Some(0) {
        gmvm::profile::set_enabled(true);
    }
    while frames < options.frames.unwrap_or(60) && !vm.ended() {
        if let Some(after) = options.profile {
            if after > 0 && frames == after {
                gmvm::profile::set_enabled(true);
            }
        }
        for (key, down) in input.remove(&frames).into_iter().flatten() {
            vm.key(key, down);
        }
        tick(&mut vm).map_err(|err| Error::new(format!("frame {frames}: {err}")))?;
        gmvm::profile::count_frame();
        frames += 1;
        for (obj, vars, every) in &options.watch {
            if frames % every.max(&1) == 0 {
                eprintln!("watch f{frames} {obj}: {}", vm.debug_watch(obj, vars));
            }
        }
        if let Some((dir, every)) = &options.dump {
            if frames % every == 0 {
                if let Some(frame) = vm.frame() {
                    std::fs::create_dir_all(dir)?;
                    frame.write_png(File::create(dir.join(format!("f{frames:06}.png")))?)?;
                    eprintln!("dump f{frames:06}: {}", vm.game_location());
                }
            }
        }
    }
    if let Some(output) = options.output {
        let frame = vm
            .frame()
            .ok_or_else(|| Error::new("game did not produce a frame"))?;
        frame.write_png(File::create(output)?)?;
    }
    println!(
        "{frames} frames, {} VM instructions, {}",
        vm.total_instructions,
        vm.game_location()
    );
    if options.profile.is_some() {
        eprint!("{}", gmvm::profile::report());
        gmvm::profile::set_enabled(false);
    }
    Ok(())
}

type InputReplay = BTreeMap<u64, Vec<(i32, bool)>>;

fn read_input(path: &Path) -> Result<InputReplay> {
    let mut input = InputReplay::new();
    for (line, text) in std::fs::read_to_string(path)?.lines().enumerate() {
        let text = text.split('#').next().unwrap_or_default().trim();
        if text.is_empty() {
            continue;
        }
        let parts: Vec<_> = text.split_whitespace().collect();
        let error = || {
            Error::new(format!(
                "{}:{}: expected FRAME KEY down|up",
                path.display(),
                line + 1
            ))
        };
        let [frame, key, direction] = parts.as_slice() else {
            return Err(error());
        };
        let frame = frame.parse().map_err(|_| error())?;
        let key = key.parse().map_err(|_| error())?;
        let down = match *direction {
            "down" => true,
            "up" => false,
            _ => return Err(error()),
        };
        input.entry(frame).or_default().push((key, down));
    }
    Ok(input)
}

fn apply_options(vm: &mut Vm, options: &Options) {
    vm.trace = options.trace;
    if let Some(budget) = options.budget {
        vm.instruction_limit = budget;
    }
}

fn start(vm: &mut Vm) -> Result<()> {
    let result = vm.start_game();
    print_log(vm);
    if result.is_ok() && std::env::var("GMVM_LAZY_TEXTURES").as_deref() != Ok("1") {
        vm.prewarm_textures();
    }
    result
}

fn tick(vm: &mut Vm) -> Result<()> {
    let result = vm.tick();
    print_log(vm);
    result
}

fn print_log(vm: &mut Vm) {
    for message in vm.debug_log.drain(..) {
        eprintln!("{message}");
    }
}

fn code_id(program: &Program, input: &str) -> Result<usize> {
    input
        .strip_prefix('#')
        .and_then(|id| id.parse::<usize>().ok())
        .filter(|id| *id < program.codes.len())
        .or_else(|| program.code_id(input))
        .ok_or_else(|| Error::new(format!("unknown code entry {input:?}")))
}

fn parse_value(input: String) -> Value {
    if let Some(literal) = input.strip_prefix("s:") {
        return Value::Text(Arc::from(literal));
    }
    match input.as_str() {
        "undefined" => Value::Undefined,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => input
            .parse::<i32>()
            .map(Value::Int)
            .or_else(|_| input.parse::<i64>().map(Value::Long))
            .or_else(|_| input.parse::<f64>().map(Value::Real))
            .unwrap_or_else(|_| Value::Text(Arc::from(input))),
    }
}

fn number(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<u64> {
    args.next()
        .and_then(|arg| arg.parse().ok())
        .ok_or_else(|| Error::new(format!("{flag} requires a nonnegative integer")))
}

fn show_info(program: &Program) {
    let info = &program.info;
    println!("{} ({})", info.display_name, info.name);
    println!(
        "GameMaker header {} | layout ≥ {} | bytecode {}",
        version(info.header_version),
        version(info.version),
        info.bytecode
    );
    println!(
        "{}×{} | {} code entries | {} scripts | {} rooms",
        info.width,
        info.height,
        program.codes.len(),
        program.script_count(),
        info.room_order.len()
    );
    for (tag, size) in &program.chunks {
        println!("{} {:>11} bytes", String::from_utf8_lossy(tag), size);
    }
}

fn version(fields: [u32; 4]) -> String {
    let [major, minor, patch, build] = fields;
    format!("{major}.{minor}.{patch}.{build}")
}

#[cfg(not(feature = "window"))]
fn play(_: Vm, _: PlayOptions) -> Result<()> {
    Err(Error::new(
        "build with --features window (default) to use play",
    ))
}

#[cfg(feature = "window")]
struct PlayerSession {
    hotkeys: gmvm::hotkeys::HotkeyConfig,
    hotkeys_path: PathBuf,
    hotkeys_mtime: Option<std::time::SystemTime>,
    last_hotkey_check: std::time::Instant,
    paused: bool,
    show_fps: bool,
    fast_forward: bool,
    user_fullscreen: Option<bool>,
    muted: bool,
    saved_volume: f32,
    master_volume: Arc<std::sync::atomic::AtomicU32>,
    fps_estimate: f64,
    fps_frames: u32,
    fps_window_start: std::time::Instant,
    toast: Option<(String, std::time::Instant)>,
    no_overlay: bool,
    overlay_child: Option<std::process::Child>,
}

#[cfg(feature = "window")]
impl Drop for PlayerSession {
    fn drop(&mut self) {
        if let Some(mut child) = self.overlay_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(feature = "window")]
impl PlayerSession {
    fn new(opts: &PlayOptions, master_volume: Arc<std::sync::atomic::AtomicU32>) -> Self {
        let hotkeys_path = gmvm::hotkeys::HotkeyConfig::config_path();
        let hotkeys = gmvm::hotkeys::HotkeyConfig::load_or_default();
        let hotkeys_mtime = gmvm::hotkeys::HotkeyConfig::mtime(&hotkeys_path);
        let now = std::time::Instant::now();
        Self {
            hotkeys,
            hotkeys_path,
            hotkeys_mtime,
            last_hotkey_check: now,
            paused: false,
            show_fps: false,
            fast_forward: false,
            user_fullscreen: if opts.fullscreen { Some(true) } else { None },
            muted: opts.volume <= 0.0,
            saved_volume: if opts.volume > 0.0 { opts.volume } else { 1.0 },
            master_volume,
            fps_estimate: 0.0,
            fps_frames: 0,
            fps_window_start: now,
            toast: None,
            no_overlay: opts.no_overlay,
            overlay_child: None,
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((
            msg.into(),
            std::time::Instant::now() + std::time::Duration::from_millis(2400),
        ));
    }

    fn maybe_reload_hotkeys(&mut self) {
        let now = std::time::Instant::now();
        if now.saturating_duration_since(self.last_hotkey_check)
            < std::time::Duration::from_millis(500)
        {
            return;
        }
        self.last_hotkey_check = now;
        let mtime = gmvm::hotkeys::HotkeyConfig::mtime(&self.hotkeys_path);
        if mtime != self.hotkeys_mtime {
            self.hotkeys_mtime = mtime;
            if let Ok(new_cfg) = gmvm::hotkeys::HotkeyConfig::load_from(&self.hotkeys_path) {
                self.hotkeys = new_cfg;
                self.set_toast("HOTKEYS RELOADED");
            }
        }
    }

    fn record_frame(&mut self) {
        self.fps_frames += 1;
        let elapsed = self.fps_window_start.elapsed().as_secs_f64();
        if elapsed >= 0.4 {
            self.fps_estimate = f64::from(self.fps_frames) / elapsed;
            self.fps_frames = 0;
            self.fps_window_start = std::time::Instant::now();
        }
    }

    fn handle_key_down(&mut self, vk: i32, vm: &Vm) -> bool {
        if self.hotkeys.toggle_menu_vk() == Some(vk) {
            self.toggle_overlay(vm.window_caption(), vm.room_name());
            return true;
        }
        if self.hotkeys.pause_vk() == Some(vk) {
            self.paused = !self.paused;
            self.set_toast(if self.paused { "PAUSED" } else { "RESUMED" });
            return true;
        }
        if self.hotkeys.toggle_fps_vk() == Some(vk) {
            self.show_fps = !self.show_fps;
            return true;
        }
        if self.hotkeys.toggle_mute_vk() == Some(vk) {
            self.muted = !self.muted;
            let vol = if self.muted { 0.0 } else { self.saved_volume };
            self.master_volume
                .store(vol.to_bits(), std::sync::atomic::Ordering::Relaxed);
            self.set_toast(if self.muted { "MUTED" } else { "AUDIO ON" });
            return true;
        }
        if self.hotkeys.toggle_fullscreen_vk() == Some(vk) {
            let current = self.user_fullscreen.unwrap_or_else(|| vm.fullscreen());
            self.user_fullscreen = Some(!current);
            return true;
        }
        if self.hotkeys.screenshot_vk() == Some(vk) {
            match save_screenshot(vm) {
                Ok(path) => {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("screenshot.png");
                    eprintln!("gmvm: screenshot saved -> {}", path.display());
                    self.set_toast(format!("SAVED {name}"));
                }
                Err(err) => {
                    eprintln!("gmvm: screenshot failed: {err}");
                    self.set_toast("SCREENSHOT ERROR");
                }
            }
            return true;
        }
        if self.hotkeys.fast_forward_vk() == Some(vk) {
            self.fast_forward = true;
            return true;
        }
        false
    }

    fn handle_key_up(&mut self, vk: i32) -> bool {
        if self.hotkeys.fast_forward_vk() == Some(vk) {
            self.fast_forward = false;
            return true;
        }
        false
    }

    fn toggle_overlay(&mut self, game_title: &str, room_name: &str) {
        if self.no_overlay {
            return;
        }
        if let Some(child) = self.overlay_child.as_mut() {
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill();
                let _ = child.wait();
                self.overlay_child = None;
                return;
            }
            self.overlay_child = None;
        }
        #[cfg(feature = "ui")]
        {
            let Ok(exe) = std::env::current_exe() else {
                self.set_toast("OVERLAY EXE ERROR");
                return;
            };
            let mut cmd = std::process::Command::new(exe);
            cmd.arg("overlay").arg("--title").arg(game_title);
            if !room_name.is_empty() {
                cmd.arg("--room").arg(room_name);
            }
            match cmd.spawn() {
                Ok(child) => {
                    self.overlay_child = Some(child);
                }
                Err(err) => {
                    eprintln!("gmvm: failed to launch native side overlay ({err})");
                    self.set_toast("OVERLAY ERROR");
                }
            }
        }
        #[cfg(not(feature = "ui"))]
        {
            let _ = (game_title, room_name);
            eprintln!("gmvm: rebuild with `--features ui` to enable the native F1 overlay");
            self.set_toast("UI FEATURE DISABLED");
        }
    }

    fn hud_text(&mut self) -> Option<String> {
        let mut parts = Vec::new();
        if self.show_fps {
            parts.push(format!("FPS:{:02.0}", self.fps_estimate));
        }
        if self.fast_forward {
            parts.push("4X".into());
        }
        if self.paused {
            parts.push("PAUSED".into());
        }
        if let Some((msg, until)) = &self.toast {
            if std::time::Instant::now() < *until {
                parts.push(msg.clone());
            } else {
                self.toast = None;
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" | "))
        }
    }
}

fn run_ui_command(mut args: impl Iterator<Item = String>) -> Result<()> {
    let initial_path = args.next().map(PathBuf::from);
    #[cfg(feature = "ui")]
    {
        gmvm_ui::run_launcher(initial_path)
    }
    #[cfg(not(feature = "ui"))]
    {
        let _ = initial_path;
        Err(Error::new(
            "native UI is disabled in this build — rebuild with `--features ui`",
        ))
    }
}

fn run_overlay_command(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut game_title = String::from("gmvm-rs");
    let mut room_name = String::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--title" | "--game" => {
                if let Some(v) = args.next() {
                    game_title = v;
                }
            }
            "--room" => {
                if let Some(v) = args.next() {
                    room_name = v;
                }
            }
            _ => {}
        }
    }
    #[cfg(feature = "ui")]
    {
        gmvm_ui::run_overlay(gmvm_ui::OverlayLaunchInfo {
            game_title,
            room_name,
        })
    }
    #[cfg(not(feature = "ui"))]
    {
        let _ = (game_title, room_name);
        Err(Error::new(
            "native overlay is disabled in this build — rebuild with `--features ui`",
        ))
    }
}

#[cfg(feature = "window")]
fn save_screenshot(vm: &Vm) -> Result<PathBuf> {
    let frame = vm
        .frame()
        .ok_or_else(|| Error::new("no frame rendered yet"))?;
    let dir = PathBuf::from("screenshots");
    std::fs::create_dir_all(&dir)?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let game_slug: String = vm
        .window_caption()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(24)
        .collect();
    let slug = game_slug.trim_matches('_');
    let slug = if slug.is_empty() { "game" } else { slug };
    let path = dir.join(format!("gmvm_{slug}_{ts}.png"));
    frame.write_png(File::create(&path)?)?;
    Ok(path)
}

#[cfg(feature = "window")]
fn draw_hud_badge(src: &[u8], width: u32, height: u32, text: &str) -> Vec<u8> {
    use font8x8::UnicodeFonts;
    let mut out = src.to_vec();
    let w = width as usize;
    let h = height as usize;
    if w < 16 || h < 16 {
        return out;
    }
    let pad_x = 5usize;
    let pad_y = 4usize;
    let box_x = 6usize;
    let box_y = 6usize;
    let box_w = (text.chars().count() * 8 + pad_x * 2).min(w.saturating_sub(box_x));
    let box_h = (8 + pad_y * 2).min(h.saturating_sub(box_y));

    for y in box_y..(box_y + box_h) {
        for x in box_x..(box_x + box_w) {
            let idx = (y * w + x) * 4;
            out[idx] = (u16::from(out[idx]) / 4) as u8;
            out[idx + 1] = (u16::from(out[idx + 1]) / 4) as u8;
            out[idx + 2] = (u16::from(out[idx + 2]) / 4 + 12).min(255) as u8;
            out[idx + 3] = 255;
        }
    }

    for (ci, ch) in text.chars().enumerate() {
        let gx = box_x + pad_x + ci * 8;
        if gx + 8 > box_x + box_w {
            break;
        }
        let glyph = font8x8::BASIC_FONTS.get(ch).unwrap_or([0; 8]);
        for (row, bits) in glyph.iter().enumerate() {
            let py = box_y + pad_y + row;
            if py >= h {
                break;
            }
            for col in 0..8 {
                if (bits >> col) & 1 != 0 {
                    let px = gx + col;
                    if px < w {
                        let idx = (py * w + px) * 4;
                        out[idx] = 235;
                        out[idx + 1] = 245;
                        out[idx + 2] = 255;
                        out[idx + 3] = 255;
                    }
                }
            }
        }
    }
    out
}

#[cfg(feature = "window")]
fn play(mut vm: Vm, opts: PlayOptions) -> Result<()> {
    use sdl2::event::Event;
    use sdl2::pixels::PixelFormatEnum;
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, Instant};

    sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "0");
    let sdl = sdl2::init().map_err(Error::new)?;
    let video = sdl.video().map_err(Error::new)?;
    let desktop = video
        .current_display_mode(0)
        .ok()
        .map(|mode| (mode.w.max(1) as u32, mode.h.max(1) as u32));
    if let Some((dw, dh)) = desktop {
        vm.set_display_size(dw, dh);
    }
    let mut pads = sdl.game_controller().ok().map(|subsystem| {
        vm.enable_gamepads();
        Controllers::new(subsystem)
    });
    if let Some(controllers) = pads.as_mut() {
        controllers.update(&mut vm, false);
    }
    let master_volume = Arc::new(AtomicU32::new(opts.volume.to_bits()));
    let audio = match open_audio(&sdl, vm.audio_output(), Arc::clone(&master_volume)) {
        Ok(device) => {
            vm.use_audio_device_clock();
            Some(device)
        }
        Err(error) => {
            eprintln!("gmvm: audio output unavailable ({error})");
            None
        }
    };
    start(&mut vm)?;
    let (init_w, init_h) = scaled_window_size(&vm, desktop, opts.scale);
    let title = vm.window_caption().to_owned();
    let mut window = video
        .window(&title, init_w.clamp(1, 4096), init_h.clamp(1, 4096))
        .position_centered()
        .resizable()
        .metal_view()
        .build()
        .map_err(|err| Error::new(err.to_string()))?;
    apply_window_icon(&vm, &mut window);
    let mut event_pump = sdl.event_pump().map_err(Error::new)?;
    if let Some(audio) = &audio {
        audio.resume();
    }
    let mut window_state = (title, (init_w, init_h), sdl2::video::FullscreenType::Off);
    let mut session = PlayerSession::new(&opts, master_volume);
    let frame_limit = opts.frames;
    let mut frames = 0;

    #[cfg(feature = "gpu")]
    let mut gpu = {
        let is_termux = cfg!(target_os = "android") || std::env::var_os("TERMUX_VERSION").is_some();
        let force_wgpu = std::env::var("GMVM_FORCE_WGPU")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if is_termux && !force_wgpu {
            eprintln!(
                "gmvm: Termux/Android X11 detected, using SDL2 hardware renderer (set GMVM_FORCE_WGPU=1 to override)"
            );
            None
        } else {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                gmvm::gpu::GpuPresenter::new(&window, init_w, init_h)
            })) {
                Ok(Ok(presenter)) => {
                    eprintln!("gmvm: wgpu GPU accelerated ({})", presenter.adapter_name());
                    Some(presenter)
                }
                Ok(Err(err)) => {
                    eprintln!("gmvm: wgpu unavailable ({err}), falling back to SDL2 renderer");
                    None
                }
                Err(_) => {
                    eprintln!(
                        "gmvm: wgpu surface unsupported on this display backend, falling back to SDL2 renderer"
                    );
                    None
                }
            }
        }
    };
    #[cfg(not(feature = "gpu"))]
    let mut gpu: Option<()> = None;

    if gpu.is_some() {
        #[cfg(feature = "gpu")]
        {
            let gpu = gpu.as_mut().unwrap();
            let use_gpu_draw = std::env::var("GMVM_GPU_DRAW")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            let force_gpu_shaders = std::env::var("GMVM_FORCE_GPU_SHADERS")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            vm.attach_gpu_executor(gpu.shader_executor());
            if force_gpu_shaders {
                vm.set_force_gpu_shaders(true);
            }
            if use_gpu_draw {
                vm.set_gpu_recording(true);
            }
            #[cfg(feature = "ui")]
            let mut in_game_overlay =
                gmvm_ui::wgpu_overlay::InGameOverlay::new(gpu.device(), gpu.surface_format());
            #[cfg(feature = "ui")]
            let mut text_input_active = false;

            let mut live_scale = opts.scale;
            let mut last_gpu_gen = vm.game_generation();
            let mut next_vm_tick = Instant::now();
            let mut next_present = Instant::now();
            let mut last_tick: Option<Instant> = None;
            let overlay_hz = video
                .current_display_mode(0)
                .ok()
                .map(|m| (m.refresh_rate as f64).clamp(60.0, 144.0))
                .unwrap_or(60.0);
            while !vm.ended() && frame_limit.is_none_or(|limit| frames < limit) {
                session.maybe_reload_hotkeys();
                #[cfg(feature = "ui")]
                {
                    let want_text = in_game_overlay.is_open();
                    if want_text && !text_input_active {
                        video.text_input().start();
                        text_input_active = true;
                    } else if !want_text && text_input_active {
                        video.text_input().stop();
                        text_input_active = false;
                    }
                    if let Some(copy) = in_game_overlay.take_clipboard_copy() {
                        let _ = video.clipboard().set_clipboard_text(&copy);
                    }
                    if in_game_overlay.is_open() {
                        in_game_overlay.update_session_info(vm.window_caption(), vm.room_name());
                    }
                    if let Some(delta) = in_game_overlay.take_live_settings() {
                        if let Some(vol) = delta.volume {
                            session.saved_volume = vol;
                            if !session.muted {
                                session
                                    .master_volume
                                    .store(vol.to_bits(), std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        if let Some(fs) = delta.fullscreen {
                            session.user_fullscreen = Some(fs);
                        }
                        if let Some(new_scale) = delta.scale {
                            live_scale = (new_scale > 0).then_some(new_scale);
                        }
                    }
                }
                let frame_dims = vm
                    .frame()
                    .map(|f| f.dimensions())
                    .unwrap_or_else(|| vm.window_size());
                let win_dims = window.size();
                for event in event_pump.poll_iter() {
                    #[cfg(feature = "ui")]
                    let overlay_open = in_game_overlay.is_open();
                    #[cfg(not(feature = "ui"))]
                    let overlay_open = false;

                    match event {
                        Event::Quit { .. } => return Ok(()),
                        Event::Window {
                            win_event:
                                sdl2::event::WindowEvent::Resized(w, h)
                                | sdl2::event::WindowEvent::SizeChanged(w, h),
                            ..
                        } => {
                            if w > 0 && h > 0 {
                                gpu.resize(w as u32, h as u32);
                            }
                        }
                        Event::Window {
                            win_event: sdl2::event::WindowEvent::FocusLost,
                            ..
                        } => {
                            session.fast_forward = false;
                            vm.clear_input();
                            vm.stop_gamepad_vibration();
                        }
                        Event::KeyDown {
                            scancode,
                            keycode,
                            keymod,
                            repeat,
                            ..
                        } => {
                            if !repeat {
                                if let Some(vk) = event_key_id(scancode, keycode) {
                                    #[cfg(feature = "ui")]
                                    if !session.no_overlay
                                        && session.hotkeys.toggle_menu_vk() == Some(vk)
                                    {
                                        in_game_overlay.toggle(vm.window_caption(), vm.room_name());
                                        vm.clear_input();
                                        vm.stop_gamepad_vibration();
                                        continue;
                                    }
                                    if !overlay_open {
                                        if !session.handle_key_down(vk, &vm) {
                                            vm.key(vk, true);
                                        }
                                        continue;
                                    }
                                }
                            }
                            #[cfg(feature = "ui")]
                            if overlay_open {
                                let mods = sdl_mods_to_egui(keymod);
                                in_game_overlay.set_modifiers(mods);
                                if let Some(kc) = keycode {
                                    if mods.command {
                                        match kc {
                                            sdl2::keyboard::Keycode::V => {
                                                if let Ok(t) = video.clipboard().clipboard_text() {
                                                    if !t.is_empty() {
                                                        in_game_overlay.push_paste(t);
                                                    }
                                                }
                                                continue;
                                            }
                                            sdl2::keyboard::Keycode::C => {
                                                in_game_overlay.push_copy();
                                                continue;
                                            }
                                            sdl2::keyboard::Keycode::X => {
                                                in_game_overlay.push_cut();
                                                continue;
                                            }
                                            _ => {}
                                        }
                                    }
                                    if let Some(ek) = sdl_key_to_egui(kc) {
                                        in_game_overlay.push_key(ek, true, repeat);
                                    }
                                }
                            }
                        }
                        Event::KeyUp {
                            scancode,
                            keycode,
                            keymod,
                            ..
                        } => {
                            #[cfg(feature = "ui")]
                            if overlay_open {
                                in_game_overlay.set_modifiers(sdl_mods_to_egui(keymod));
                                if let Some(ek) = keycode.and_then(sdl_key_to_egui) {
                                    in_game_overlay.push_key(ek, false, false);
                                }
                                continue;
                            }
                            if let Some(vk) = event_key_id(scancode, keycode) {
                                if !session.handle_key_up(vk) {
                                    vm.key(vk, false);
                                }
                            }
                        }
                        Event::TextInput { text, .. } =>
                        {
                            #[cfg(feature = "ui")]
                            if overlay_open && !text.is_empty() {
                                in_game_overlay.push_text(text);
                            }
                        }
                        Event::ControllerDeviceAdded { which, .. } => {
                            if let Some(controller) = pads.as_mut() {
                                controller.open(which);
                            }
                        }
                        Event::ControllerDeviceRemoved { which, .. } => {
                            if let Some(controller) = pads.as_mut() {
                                controller.remove(which, &mut vm);
                            }
                        }
                        Event::MouseMotion { x, y, .. } => {
                            #[cfg(feature = "ui")]
                            if overlay_open {
                                in_game_overlay.push_mouse_move(x as f32, y as f32);
                                continue;
                            }
                            let [mx, my] = map_letterboxed_mouse(x, y, win_dims, frame_dims);
                            vm.mouse_move(mx, my);
                        }
                        Event::MouseButtonDown {
                            mouse_btn, x, y, ..
                        } => {
                            #[cfg(feature = "ui")]
                            if overlay_open {
                                if let Some(btn) = sdl_mouse_to_egui(mouse_btn) {
                                    in_game_overlay
                                        .push_mouse_button(btn, true, x as f32, y as f32);
                                }
                                continue;
                            }
                            vm.mouse_button(mouse_id(mouse_btn), true);
                        }
                        Event::MouseButtonUp {
                            mouse_btn, x, y, ..
                        } => {
                            #[cfg(feature = "ui")]
                            if overlay_open {
                                if let Some(btn) = sdl_mouse_to_egui(mouse_btn) {
                                    in_game_overlay
                                        .push_mouse_button(btn, false, x as f32, y as f32);
                                }
                                continue;
                            }
                            vm.mouse_button(mouse_id(mouse_btn), false);
                        }
                        Event::MouseWheel { x, y, .. } => {
                            #[cfg(feature = "ui")]
                            if overlay_open {
                                in_game_overlay.push_mouse_wheel(x as f32, y as f32);
                                continue;
                            }
                            vm.mouse_wheel(y);
                        }
                        _ => {}
                    }
                }
                #[cfg(feature = "ui")]
                let overlay_for_pad = in_game_overlay.is_open();
                #[cfg(not(feature = "ui"))]
                let overlay_for_pad = false;
                if let Some(controller) = pads.as_mut() {
                    controller.update(&mut vm, session.paused || overlay_for_pad);
                }
                #[cfg(feature = "ui")]
                let overlay_active = in_game_overlay.is_open();
                #[cfg(not(feature = "ui"))]
                let overlay_active = false;

                let vm_step = Duration::from_secs_f64(1.0 / vm.frame_rate().max(1.0));
                let now_for_vm = Instant::now();
                let should_tick_vm =
                    !overlay_active || session.fast_forward || now_for_vm >= next_vm_tick;

                if !session.paused && should_tick_vm {
                    let steps = if session.fast_forward { 4 } else { 1 };
                    for _ in 0..steps {
                        if vm.ended() || frame_limit.is_some_and(|limit| frames >= limit) {
                            break;
                        }
                        let tick_now = Instant::now();
                        let delta_us = last_tick.map_or_else(
                            || 1_000_000.0 / vm.frame_rate().max(1.0),
                            |prev| {
                                tick_now.saturating_duration_since(prev).as_secs_f64() * 1_000_000.0
                            },
                        );
                        last_tick = Some(tick_now);
                        vm.set_delta_time_us(delta_us);
                        tick(&mut vm)?;
                        frames += 1;
                    }
                    session.record_frame();
                    if overlay_active {
                        next_vm_tick += vm_step;
                        if now_for_vm.saturating_duration_since(next_vm_tick) > vm_step * 2 {
                            next_vm_tick = now_for_vm + vm_step;
                        }
                    } else {
                        next_vm_tick = Instant::now() + vm_step;
                    }
                } else if session.paused && !overlay_active {
                    session.record_frame();
                }
                update_window(
                    &vm,
                    desktop,
                    live_scale,
                    session.user_fullscreen,
                    &mut window,
                    &mut window_state,
                )?;
                let (dw, dh) = window.drawable_size();
                gpu.resize(dw, dh);
                let cur_gen = vm.game_generation();
                if cur_gen != last_gpu_gen {
                    gpu.reset_asset_caches();
                    last_gpu_gen = cur_gen;
                }
                let hud = session.hud_text();
                let (win_w, _) = window.size();
                let ppp = if win_w > 0 {
                    (dw as f32 / win_w as f32).max(1.0)
                } else {
                    1.0
                };
                #[cfg(feature = "ui")]
                let mut draw_ov = |dev: &gmvm_ui::wgpu::Device,
                                   q: &gmvm_ui::wgpu::Queue,
                                   enc: &mut gmvm_ui::wgpu::CommandEncoder,
                                   view: &gmvm_ui::wgpu::TextureView,
                                   w: u32,
                                   h: u32| {
                    if in_game_overlay.is_open() {
                        in_game_overlay.render(dev, q, enc, view, w, h, ppp);
                    }
                };
                #[cfg(not(feature = "ui"))]
                let mut draw_ov = |_: &_, _: &_, _: &mut _, _: &_, _: u32, _: u32| {};

                if use_gpu_draw && vm.gpu_frame().commands.len() > 1 && hud.is_none() {
                    gpu.present_gpu_with_overlay(
                        vm.gpu_frame(),
                        vm.graphics(),
                        vm.shader_sources(),
                        &mut draw_ov,
                    )?;
                } else if let Some(frame) = vm.frame() {
                    let (fw, fh) = frame.dimensions();
                    if let Some(text) = hud {
                        let badged = draw_hud_badge(frame.pixels(), fw, fh, &text);
                        gpu.present_with_overlay(&badged, fw, fh, &mut draw_ov)?;
                    } else {
                        gpu.present_with_overlay(frame.pixels(), fw, fh, &mut draw_ov)?;
                    }
                }
                if !session.fast_forward {
                    let present_hz = if overlay_active {
                        overlay_hz.max(vm.frame_rate().max(1.0))
                    } else {
                        vm.frame_rate().max(1.0)
                    };
                    let step = Duration::from_secs_f64(1.0 / present_hz);
                    next_present += step;
                    let now = Instant::now();
                    if let Some(delay) = next_present.checked_duration_since(now) {
                        if delay > Duration::from_millis(2) {
                            std::thread::sleep(delay - Duration::from_millis(1));
                        }
                        while Instant::now() < next_present {
                            std::hint::spin_loop();
                        }
                    } else if now.saturating_duration_since(next_present) > step * 2 {
                        next_present = now;
                    }
                } else {
                    next_present = Instant::now();
                }
            }
            return Ok(());
        }
    }

    let mut renderer = window
        .into_canvas()
        .build()
        .map_err(|err| Error::new(err.to_string()))?;
    let textures = renderer.texture_creator();
    let mut texture = None;
    let mut current_size = (0, 0);
    let mut next_frame = Instant::now();
    let mut last_tick: Option<Instant> = None;
    while !vm.ended() && frame_limit.is_none_or(|limit| frames < limit) {
        session.maybe_reload_hotkeys();
        for event in event_pump.poll_iter() {
            match event {
                Event::Quit { .. } => return Ok(()),
                Event::Window {
                    win_event: sdl2::event::WindowEvent::FocusLost,
                    ..
                } => {
                    session.fast_forward = false;
                    vm.clear_input();
                }
                Event::KeyDown {
                    scancode,
                    keycode,
                    repeat: false,
                    ..
                } => {
                    if let Some(vk) = event_key_id(scancode, keycode) {
                        if !session.handle_key_down(vk, &vm) {
                            vm.key(vk, true);
                        }
                    }
                }
                Event::KeyUp {
                    scancode, keycode, ..
                } => {
                    if let Some(vk) = event_key_id(scancode, keycode) {
                        if !session.handle_key_up(vk) {
                            vm.key(vk, false);
                        }
                    }
                }
                Event::ControllerDeviceAdded { which, .. } => {
                    if let Some(controller) = pads.as_mut() {
                        controller.open(which);
                    }
                }
                Event::ControllerDeviceRemoved { which, .. } => {
                    if let Some(controller) = pads.as_mut() {
                        controller.remove(which, &mut vm);
                    }
                }
                Event::MouseMotion { x, y, .. } => {
                    vm.mouse_move(f64::from(x), f64::from(y));
                }
                Event::MouseButtonDown { mouse_btn, .. } => {
                    vm.mouse_button(mouse_id(mouse_btn), true);
                }
                Event::MouseButtonUp { mouse_btn, .. } => {
                    vm.mouse_button(mouse_id(mouse_btn), false);
                }
                Event::MouseWheel { y, .. } => {
                    vm.mouse_wheel(y);
                }
                _ => {}
            }
        }
        if let Some(controller) = pads.as_mut() {
            controller.update(&mut vm, session.paused);
        }
        if !session.paused {
            let steps = if session.fast_forward { 4 } else { 1 };
            for _ in 0..steps {
                if vm.ended() || frame_limit.is_some_and(|limit| frames >= limit) {
                    break;
                }
                let tick_now = Instant::now();
                let delta_us = last_tick.map_or_else(
                    || 1_000_000.0 / vm.frame_rate().max(1.0),
                    |prev| tick_now.saturating_duration_since(prev).as_secs_f64() * 1_000_000.0,
                );
                last_tick = Some(tick_now);
                vm.set_delta_time_us(delta_us);
                tick(&mut vm)?;
                frames += 1;
            }
        }
        session.record_frame();
        update_window(
            &vm,
            desktop,
            opts.scale,
            session.user_fullscreen,
            renderer.window_mut(),
            &mut window_state,
        )?;
        if let Some(frame) = vm.frame() {
            let size = frame.dimensions();
            if size != current_size {
                current_size = size;
                renderer
                    .set_logical_size(size.0, size.1)
                    .map_err(|err| Error::new(err.to_string()))?;
                texture = Some(
                    textures
                        .create_texture_streaming(PixelFormatEnum::RGBA32, size.0, size.1)
                        .map_err(|err| Error::new(err.to_string()))?,
                );
            }
            let texture = texture.as_mut().unwrap();
            if let Some(text) = session.hud_text() {
                let badged = draw_hud_badge(frame.pixels(), size.0, size.1, &text);
                texture
                    .update(None, &badged, size.0 as usize * 4)
                    .map_err(|err| Error::new(err.to_string()))?;
            } else {
                texture
                    .update(None, frame.pixels(), size.0 as usize * 4)
                    .map_err(|err| Error::new(err.to_string()))?;
            }
            renderer.set_draw_color(sdl2::pixels::Color::RGB(0, 0, 0));
            renderer.clear();
            renderer.copy(texture, None, None).map_err(Error::new)?;
            renderer.present();
        }
        if !session.fast_forward {
            let step = Duration::from_secs_f64(1.0 / vm.frame_rate().max(1.0));
            next_frame += step;
            let now = Instant::now();
            if let Some(delay) = next_frame.checked_duration_since(now) {
                if delay > Duration::from_millis(2) {
                    std::thread::sleep(delay - Duration::from_millis(1));
                }
                while Instant::now() < next_frame {
                    std::hint::spin_loop();
                }
            } else if now.saturating_duration_since(next_frame) > step * 2 {
                next_frame = now;
            }
        } else {
            next_frame = Instant::now();
        }
    }
    Ok(())
}

#[cfg(all(feature = "window", feature = "gpu"))]
fn map_letterboxed_mouse(x: i32, y: i32, win: (u32, u32), frame: (u32, u32)) -> [f64; 2] {
    let ww = f64::from(win.0.max(1));
    let wh = f64::from(win.1.max(1));
    let fw = f64::from(frame.0.max(1));
    let fh = f64::from(frame.1.max(1));
    let win_aspect = ww / wh;
    let tex_aspect = fw / fh;
    let (scale_x, scale_y) = if win_aspect > tex_aspect {
        (tex_aspect / win_aspect, 1.0)
    } else {
        (1.0, win_aspect / tex_aspect)
    };
    let view_w = ww * scale_x;
    let view_h = wh * scale_y;
    let ox = (ww - view_w) * 0.5;
    let oy = (wh - view_h) * 0.5;
    [
        ((f64::from(x) - ox) / view_w.max(1.0) * fw).clamp(0.0, fw),
        ((f64::from(y) - oy) / view_h.max(1.0) * fh).clamp(0.0, fh),
    ]
}

#[cfg(feature = "window")]
struct DeviceMixer {
    source: gmvm::AudioOutput,
    rate: u32,
    master_volume: Arc<std::sync::atomic::AtomicU32>,
}

#[cfg(feature = "window")]
impl sdl2::audio::AudioCallback for DeviceMixer {
    type Channel = f32;

    fn callback(&mut self, samples: &mut [f32]) {
        self.source.render(self.rate, samples);
        let gain = f32::from_bits(
            self.master_volume
                .load(std::sync::atomic::Ordering::Relaxed),
        );
        if (gain - 1.0).abs() > f32::EPSILON {
            for s in samples.iter_mut() {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
        }
    }
}

#[cfg(feature = "window")]
fn open_audio(
    sdl: &sdl2::Sdl,
    source: gmvm::AudioOutput,
    master_volume: Arc<std::sync::atomic::AtomicU32>,
) -> Result<sdl2::audio::AudioDevice<DeviceMixer>> {
    let audio = sdl.audio().map_err(Error::new)?;
    let spec = sdl2::audio::AudioSpecDesired {
        freq: Some(gmvm::SAMPLE_RATE as i32),
        channels: Some(2),
        samples: Some(512),
    };
    let device = audio
        .open_playback(None, &spec, |spec| DeviceMixer {
            source,
            rate: spec.freq as u32,
            master_volume,
        })
        .map_err(Error::new)?;
    if device.spec().channels != 2 {
        return Err(Error::new("SDL2 could not provide stereo audio"));
    }
    Ok(device)
}

#[cfg(feature = "window")]
fn scaled_window_size(
    vm: &Vm,
    desktop: Option<(u32, u32)>,
    explicit_scale: Option<u32>,
) -> (u32, u32) {
    let (width, height) = vm.window_size();
    if let Some(scale) = explicit_scale {
        return (width.saturating_mul(scale), height.saturating_mul(scale));
    }
    if vm.has_explicit_window_size() {
        return (width, height);
    }
    if let Some((dw, dh)) = desktop {
        let max_w = (dw * 9 / 10).max(width);
        let max_h = (dh * 9 / 10).max(height);
        let scale = (max_w / width.max(1)).min(max_h / height.max(1)).max(1);
        return (width.saturating_mul(scale), height.saturating_mul(scale));
    }
    (width, height)
}

#[cfg(feature = "window")]
fn update_window(
    vm: &Vm,
    desktop: Option<(u32, u32)>,
    explicit_scale: Option<u32>,
    user_fullscreen: Option<bool>,
    window: &mut sdl2::video::Window,
    state: &mut (String, (u32, u32), sdl2::video::FullscreenType),
) -> Result<()> {
    use sdl2::video::FullscreenType;
    let size = scaled_window_size(vm, desktop, explicit_scale);
    if size != state.1 {
        window
            .set_size(size.0.clamp(1, 8192), size.1.clamp(1, 8192))
            .map_err(|err| Error::new(err.to_string()))?;
        window.set_position(
            sdl2::video::WindowPos::Centered,
            sdl2::video::WindowPos::Centered,
        );
        state.1 = size;
    }
    if vm.window_caption() != state.0 {
        window
            .set_title(vm.window_caption())
            .map_err(|err| Error::new(err.to_string()))?;
        apply_window_icon(vm, window);
        state.0 = vm.window_caption().to_owned();
    }
    let want_fs = user_fullscreen.unwrap_or_else(|| vm.fullscreen());
    let fullscreen = if want_fs {
        if vm.borderless_fullscreen() || user_fullscreen == Some(true) {
            FullscreenType::Desktop
        } else {
            FullscreenType::True
        }
    } else {
        FullscreenType::Off
    };
    if fullscreen != state.2 {
        window.set_fullscreen(fullscreen).map_err(Error::new)?;
        state.2 = fullscreen;
    }
    Ok(())
}

#[cfg(feature = "window")]
struct Controllers {
    subsystem: sdl2::GameControllerSubsystem,
    devices: Vec<Option<sdl2::controller::GameController>>,
    rumble_tick: u32,
}

#[cfg(feature = "window")]
impl Controllers {
    fn new(subsystem: sdl2::GameControllerSubsystem) -> Self {
        let count = subsystem.num_joysticks().unwrap_or(0);
        let mut controllers = Self {
            subsystem,
            devices: Vec::new(),
            rumble_tick: 0,
        };
        for index in 0..count {
            controllers.open(index);
        }
        controllers
    }

    fn open(&mut self, index: u32) {
        if let Ok(controller) = self.subsystem.open(index) {
            let input_id = controller.instance_id();
            if self
                .devices
                .iter()
                .flatten()
                .any(|device| device.instance_id() == input_id)
            {
                return;
            }
            if let Some(slot) = self.devices.iter_mut().find(|slot| slot.is_none()) {
                *slot = Some(controller);
            } else {
                self.devices.push(Some(controller));
            }
        }
    }

    fn remove(&mut self, instance_id: u32, vm: &mut Vm) {
        if let Some((slot, device)) = self.devices.iter_mut().enumerate().find(|(_, device)| {
            device
                .as_ref()
                .is_some_and(|device| device.instance_id() == instance_id)
        }) {
            *device = None;
            vm.remove_gamepad(slot as i32);
        }
    }

    fn update(&mut self, vm: &mut Vm, paused: bool) {
        use sdl2::controller::{Axis, Button};
        self.rumble_tick = self.rumble_tick.wrapping_add(1);
        let keepalive = self.rumble_tick % 12 == 0;
        for (slot, device) in self
            .devices
            .iter_mut()
            .enumerate()
            .filter_map(|(slot, device)| device.as_mut().map(|device| (slot, device)))
        {
            let (buttons, axes) = if paused {
                ([0.0; 16], [0.0; 4])
            } else {
                let button = |value| f64::from(u8::from(device.button(value)));
                let axis = |value| (f64::from(device.axis(value)) / 32767.0).clamp(-1.0, 1.0);
                (
                    [
                        button(Button::A),
                        button(Button::B),
                        button(Button::X),
                        button(Button::Y),
                        button(Button::LeftShoulder),
                        button(Button::RightShoulder),
                        axis(Axis::TriggerLeft).max(0.0),
                        axis(Axis::TriggerRight).max(0.0),
                        button(Button::Back),
                        button(Button::Start),
                        button(Button::LeftStick),
                        button(Button::RightStick),
                        button(Button::DPadUp),
                        button(Button::DPadDown),
                        button(Button::DPadLeft),
                        button(Button::DPadRight),
                    ],
                    [
                        axis(Axis::LeftX),
                        axis(Axis::LeftY),
                        axis(Axis::RightX),
                        axis(Axis::RightY),
                    ],
                )
            };
            vm.update_gamepad(slot as i32, &device.name(), buttons, axes);

            // Apply SDL2 haptic rumble & controller LED color requested by GML.
            let (dirty_vib, dirty_led) = vm.take_gamepad_feedback(slot as i32);
            if paused {
                let _ = device.set_rumble(0, 0, 0);
            } else if let Some((l, r)) = dirty_vib {
                let low = (l.clamp(0.0, 1.0) * 65535.0).round() as u16;
                let high = (r.clamp(0.0, 1.0) * 65535.0).round() as u16;
                let dur = if low == 0 && high == 0 { 0 } else { 500 };
                let _ = device.set_rumble(low, high, dur);
            } else if keepalive {
                let (l, r) = vm.gamepad_vibration(slot as i32);
                if l > 0.0 || r > 0.0 {
                    let low = (l.clamp(0.0, 1.0) * 65535.0).round() as u16;
                    let high = (r.clamp(0.0, 1.0) * 65535.0).round() as u16;
                    let _ = device.set_rumble(low, high, 500);
                }
            }
            if let Some([r, g, b]) = dirty_led {
                let _ = device.set_led(r, g, b);
            }
        }
    }
}

#[cfg(feature = "window")]
fn apply_window_icon(vm: &Vm, window: &mut sdl2::video::Window) {
    let Some(icon) = vm.game_icon() else {
        return;
    };
    let (w, h) = icon.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let mut pixels = icon.pixels().to_vec();
    if let Ok(surface) = sdl2::surface::Surface::from_data(
        &mut pixels,
        w,
        h,
        w * 4,
        sdl2::pixels::PixelFormatEnum::RGBA32,
    ) {
        window.set_icon(&surface);
    }
}

#[cfg(feature = "window")]
fn event_key_id(
    scancode: Option<sdl2::keyboard::Scancode>,
    keycode: Option<sdl2::keyboard::Keycode>,
) -> Option<i32> {
    if let Some(vk) = scancode.and_then(scancode_id) {
        return Some(vk);
    }
    keycode.map(key_id)
}

#[cfg(feature = "window")]
fn scancode_id(scancode: sdl2::keyboard::Scancode) -> Option<i32> {
    use sdl2::keyboard::Scancode as S;
    Some(match scancode {
        S::A => 65,
        S::B => 66,
        S::C => 67,
        S::D => 68,
        S::E => 69,
        S::F => 70,
        S::G => 71,
        S::H => 72,
        S::I => 73,
        S::J => 74,
        S::K => 75,
        S::L => 76,
        S::M => 77,
        S::N => 78,
        S::O => 79,
        S::P => 80,
        S::Q => 81,
        S::R => 82,
        S::S => 83,
        S::T => 84,
        S::U => 85,
        S::V => 86,
        S::W => 87,
        S::X => 88,
        S::Y => 89,
        S::Z => 90,
        S::Num0 => 48,
        S::Num1 => 49,
        S::Num2 => 50,
        S::Num3 => 51,
        S::Num4 => 52,
        S::Num5 => 53,
        S::Num6 => 54,
        S::Num7 => 55,
        S::Num8 => 56,
        S::Num9 => 57,
        S::Kp0 => 96,
        S::Kp1 => 97,
        S::Kp2 => 98,
        S::Kp3 => 99,
        S::Kp4 => 100,
        S::Kp5 => 101,
        S::Kp6 => 102,
        S::Kp7 => 103,
        S::Kp8 => 104,
        S::Kp9 => 105,
        S::Left => 37,
        S::Up => 38,
        S::Right => 39,
        S::Down => 40,
        S::Return | S::KpEnter => 13,
        S::Escape => 27,
        S::Backspace => 8,
        S::Tab => 9,
        S::Space => 32,
        S::LShift | S::RShift => 16,
        S::LCtrl | S::RCtrl => 17,
        S::LAlt | S::RAlt => 18,
        S::Insert => 45,
        S::Delete => 46,
        S::Home => 36,
        S::End => 35,
        S::PageUp => 33,
        S::PageDown => 34,
        S::F1 => 112,
        S::F2 => 113,
        S::F3 => 114,
        S::F4 => 115,
        S::F5 => 116,
        S::F6 => 117,
        S::F7 => 118,
        S::F8 => 119,
        S::F9 => 120,
        S::F10 => 121,
        S::F11 => 122,
        S::F12 => 123,
        S::Grave => 192,
        S::Minus => 189,
        S::Equals => 187,
        S::LeftBracket => 219,
        S::RightBracket => 221,
        S::Backslash => 220,
        S::Semicolon => 186,
        S::Apostrophe => 222,
        S::Comma => 188,
        S::Period => 190,
        S::Slash => 191,
        _ => return None,
    })
}

#[cfg(feature = "window")]
fn key_id(key: sdl2::keyboard::Keycode) -> i32 {
    use sdl2::keyboard::Keycode as Key;
    match key {
        Key::LEFT => 37,
        Key::UP => 38,
        Key::RIGHT => 39,
        Key::DOWN => 40,
        Key::LSHIFT | Key::RSHIFT => 16,
        Key::LCTRL | Key::RCTRL => 17,
        Key::LALT | Key::RALT => 18,
        Key::INSERT => 45,
        Key::DELETE => 46,
        Key::HOME => 36,
        Key::END => 35,
        Key::PAGEUP => 33,
        Key::PAGEDOWN => 34,
        Key::F1 => 112,
        Key::F2 => 113,
        Key::F3 => 114,
        Key::F4 => 115,
        Key::F5 => 116,
        Key::F6 => 117,
        Key::F7 => 118,
        Key::F8 => 119,
        Key::F9 => 120,
        Key::F10 => 121,
        Key::F11 => 122,
        Key::F12 => 123,
        Key::KP_ENTER => 13,
        _ => {
            let raw = key.into_i32();
            if let Ok(ascii) = u8::try_from(raw) {
                i32::from(ascii.to_ascii_uppercase())
            } else {
                raw
            }
        }
    }
}

#[cfg(feature = "window")]
fn mouse_id(button: sdl2::mouse::MouseButton) -> i32 {
    use sdl2::mouse::MouseButton;
    match button {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 3,
        MouseButton::X1 => 4,
        MouseButton::X2 => 5,
        _ => 0,
    }
}

fn run_pack_command(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut input_dir: Option<PathBuf> = None;
    let mut output_zip: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" | "help" => {
                print!("{PACK_HELP}");
                return Ok(());
            }
            "-o" | "-out" | "--out" | "--output" => {
                output_zip = Some(
                    args.next()
                        .ok_or_else(|| Error::new("missing output .zip path after -o"))?
                        .into(),
                );
            }
            other if other.starts_with('-') => {
                return Err(Error::new(format!(
                    "unknown pack option {other}\nRun 'gmvm pack --help' for options."
                )));
            }
            pos => {
                if input_dir.is_some() {
                    return Err(Error::new(format!("unexpected extra argument '{pos}'")));
                }
                input_dir = Some(PathBuf::from(pos));
            }
        }
    }
    let dir = input_dir.ok_or_else(|| Error::new(PACK_HELP))?;
    let out = output_zip.unwrap_or_else(|| {
        let stem = dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("game");
        PathBuf::from(format!("{stem}.zip"))
    });
    let report = gmvm::pack::pack_game_dir(&dir, &out)?;
    println!(
        "Packed {} file(s) ({:.1} MB, skipped {} junk/binaries) -> {}",
        report.files_packed,
        report.total_bytes as f64 / (1024.0 * 1024.0),
        report.files_skipped,
        report.output_zip.display()
    );
    Ok(())
}

fn run_serve_command(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut host = "0.0.0.0".to_string();
    let mut port: u16 = 8080;
    let mut web_dir: Option<PathBuf> = None;
    let mut game_path: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" | "help" => {
                print!("{SERVE_HELP}");
                return Ok(());
            }
            "-p" | "--port" => {
                let raw = args
                    .next()
                    .ok_or_else(|| Error::new("--port requires a port number"))?;
                port = raw
                    .parse()
                    .map_err(|_| Error::new(format!("invalid port '{raw}'")))?;
            }
            "--host" => {
                host = args
                    .next()
                    .ok_or_else(|| Error::new("--host requires a bind address"))?;
            }
            "--web-dir" => {
                web_dir = Some(
                    args.next()
                        .ok_or_else(|| Error::new("--web-dir requires a directory path"))?
                        .into(),
                );
            }
            other if other.starts_with('-') => {
                return Err(Error::new(format!(
                    "unknown serve option {other}\nRun 'gmvm serve --help' for options."
                )));
            }
            pos => {
                if game_path.is_some() {
                    return Err(Error::new(format!("unexpected extra argument '{pos}'")));
                }
                game_path = Some(PathBuf::from(pos));
            }
        }
    }

    let opts = gmvm::serve::ServeOptions {
        host,
        port,
        web_dir: web_dir.unwrap_or_else(gmvm::serve::default_web_dir),
        game_path,
    };
    gmvm::serve::serve(opts)
}

fn run_saves_command(mut args: impl Iterator<Item = String>) -> Result<()> {
    use gmvm::saves::{
        OverwritePolicy, default_save_base_dir, list_game_folders, pc_dir_to_web_json,
        web_json_to_pc,
    };

    #[derive(PartialEq, Eq)]
    enum Mode {
        Auto,
        ToPc,
        ToWeb,
        List,
    }

    let mut mode = Mode::Auto;
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut game: Option<String> = None;
    let mut install = false;
    let mut policy = OverwritePolicy::Prompt;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" | "help" => {
                print!("{SAVES_HELP}");
                return Ok(());
            }
            "to-pc" | "--to-pc" => mode = Mode::ToPc,
            "to-web" | "--to-web" => mode = Mode::ToWeb,
            "--list" | "-l" | "list" => mode = Mode::List,
            "-i" | "--install" | "--apply" => install = true,
            "-y" | "--yes" | "--force" => policy = OverwritePolicy::ReplaceAll,
            "--skip-existing" => policy = OverwritePolicy::SkipAll,
            "-o" | "-out" | "--out" | "--output" => {
                output = Some(
                    args.next()
                        .ok_or_else(|| Error::new("missing output path after -out"))?
                        .into(),
                );
            }
            "-g" | "--game" => {
                game = Some(
                    args.next()
                        .ok_or_else(|| Error::new("missing game name after --game"))?,
                );
            }
            other if other.starts_with('-') => {
                return Err(Error::new(format!(
                    "unknown saves option {other}\nRun 'gmvm saves --help' for options."
                )));
            }
            pos => {
                if input.is_some() {
                    return Err(Error::new(format!("unexpected extra argument '{pos}'")));
                }
                input = Some(PathBuf::from(pos));
            }
        }
    }

    if mode == Mode::List {
        let base = default_save_base_dir()?;
        let folders = list_game_folders(&base)?;
        println!("Default save directory: {}", base.display());
        if folders.is_empty() {
            println!("  (no game save folders found)");
        } else {
            for (name, count) in folders {
                println!("  {name:<24} ({count} files)");
            }
        }
        return Ok(());
    }

    if mode == Mode::Auto {
        mode = match &input {
            Some(p)
                if p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    || p.is_file() =>
            {
                Mode::ToPc
            }
            Some(p) if p.is_dir() => Mode::ToWeb,
            None => Mode::ToWeb,
            Some(p) => {
                return Err(Error::new(format!(
                    "input path not found: {} (specify to-pc or to-web)",
                    p.display()
                )));
            }
        };
    }

    match mode {
        Mode::ToPc => {
            let json_path = input.ok_or_else(|| {
                Error::new("missing Web JSON backup path (e.g. gmvm saves backup.json -i)")
            })?;
            let report = web_json_to_pc(
                &json_path,
                output.as_deref(),
                game.as_deref(),
                install,
                policy,
            )?;
            println!(
                "Converted Web -> PC: {} file(s) written, {} skipped | games: {}",
                report.written,
                report.skipped,
                report.games.join(", ")
            );
            for p in report.output_paths {
                println!("  -> {}", p.display());
            }
        }
        Mode::ToWeb => {
            let report =
                pc_dir_to_web_json(input.as_deref(), output.as_deref(), game.as_deref(), policy)?;
            println!(
                "Converted PC -> Web JSON: {} file(s) packed, {} skipped | game: {}",
                report.written,
                report.skipped,
                report.games.join(", ")
            );
            for p in report.output_paths {
                println!("  -> {}", p.display());
            }
        }
        Mode::List | Mode::Auto => unreachable!(),
    }
    Ok(())
}

#[cfg(all(feature = "window", feature = "gpu", feature = "ui"))]
fn sdl_mouse_to_egui(btn: sdl2::mouse::MouseButton) -> Option<gmvm_ui::egui::PointerButton> {
    use gmvm_ui::egui::PointerButton;
    match btn {
        sdl2::mouse::MouseButton::Left => Some(PointerButton::Primary),
        sdl2::mouse::MouseButton::Right => Some(PointerButton::Secondary),
        sdl2::mouse::MouseButton::Middle => Some(PointerButton::Middle),
        sdl2::mouse::MouseButton::X1 => Some(PointerButton::Extra1),
        sdl2::mouse::MouseButton::X2 => Some(PointerButton::Extra2),
        _ => None,
    }
}

#[cfg(all(feature = "window", feature = "gpu", feature = "ui"))]
fn sdl_mods_to_egui(m: sdl2::keyboard::Mod) -> gmvm_ui::egui::Modifiers {
    use sdl2::keyboard::Mod;
    let ctrl = m.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
    let mac_cmd = m.intersects(Mod::LGUIMOD | Mod::RGUIMOD);
    gmvm_ui::egui::Modifiers {
        alt: m.intersects(Mod::LALTMOD | Mod::RALTMOD),
        ctrl,
        shift: m.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
        mac_cmd,
        command: if cfg!(target_os = "macos") {
            mac_cmd
        } else {
            ctrl
        },
    }
}

#[cfg(all(feature = "window", feature = "gpu", feature = "ui"))]
fn sdl_key_to_egui(kc: sdl2::keyboard::Keycode) -> Option<gmvm_ui::egui::Key> {
    use gmvm_ui::egui::Key;
    use sdl2::keyboard::Keycode as K;
    Some(match kc {
        K::Down => Key::ArrowDown,
        K::Left => Key::ArrowLeft,
        K::Right => Key::ArrowRight,
        K::Up => Key::ArrowUp,
        K::Escape => Key::Escape,
        K::Tab => Key::Tab,
        K::Backspace => Key::Backspace,
        K::Return | K::KpEnter => Key::Enter,
        K::Space => Key::Space,
        K::Insert => Key::Insert,
        K::Delete => Key::Delete,
        K::Home => Key::Home,
        K::End => Key::End,
        K::PageUp => Key::PageUp,
        K::PageDown => Key::PageDown,
        K::A => Key::A,
        K::B => Key::B,
        K::C => Key::C,
        K::D => Key::D,
        K::E => Key::E,
        K::F => Key::F,
        K::G => Key::G,
        K::H => Key::H,
        K::I => Key::I,
        K::J => Key::J,
        K::K => Key::K,
        K::L => Key::L,
        K::M => Key::M,
        K::N => Key::N,
        K::O => Key::O,
        K::P => Key::P,
        K::Q => Key::Q,
        K::R => Key::R,
        K::S => Key::S,
        K::T => Key::T,
        K::U => Key::U,
        K::V => Key::V,
        K::W => Key::W,
        K::X => Key::X,
        K::Y => Key::Y,
        K::Z => Key::Z,
        K::Num0 => Key::Num0,
        K::Num1 => Key::Num1,
        K::Num2 => Key::Num2,
        K::Num3 => Key::Num3,
        K::Num4 => Key::Num4,
        K::Num5 => Key::Num5,
        K::Num6 => Key::Num6,
        K::Num7 => Key::Num7,
        K::Num8 => Key::Num8,
        K::Num9 => Key::Num9,
        K::F1 => Key::F1,
        K::F2 => Key::F2,
        K::F3 => Key::F3,
        K::F4 => Key::F4,
        K::F5 => Key::F5,
        K::F6 => Key::F6,
        K::F7 => Key::F7,
        K::F8 => Key::F8,
        K::F9 => Key::F9,
        K::F10 => Key::F10,
        K::F11 => Key::F11,
        K::F12 => Key::F12,
        _ => return None,
    })
}
