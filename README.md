# gmvm-rs

A GameMaker Studio 2 bytecode runtime written in Rust. It loads a game's own `data.win` and runs its GML bytecode. The main target is DELTARUNE.

This is an unofficial project and it is still in development. No game files are included: you need your own copy of the game.

## What's inside

- **Player** (`play`): SDL2 window with wgpu rendering, audio, gamepad and rebindable hotkeys
- **Headless runner** (`run`): tests, input replays, frame dumps and profiling
- **Web player** (`serve`, `pack`): WebAssembly build in `web/`
- **Decompiler** (`decompile`): exports a GameMaker LTS 2026 project
- **Save converter** (`saves`): web JSON backups to PC files and back
- **Inspection** (`info`, `disasm`, `call`)
- **Qt6 launcher and in-game overlay** (`qt6/gmvm_overlay.py`)

The bytecode decoder handles revisions 13 to 17. Native YYC exports are not supported.

## Requirements

- Rust 1.87 or newer (edition 2024)
- SDL2 development package for the window build (`libsdl2-dev` on Debian and Ubuntu)
- Optional: Python 3 with PyQt6 or PySide6 for the Qt6 interface
- Optional: `wasm32-unknown-unknown` target for the web build

## Build and run

```sh
cargo build --release
./target/release/gmvm /path/to/DELTARUNE
./target/release/gmvm play /path/to/data.win --scale 2 --volume 80%
```

Keep the game's directories and sidecar files (`audiogroup*.dat`, `mus/`, `lang/`) next to `data.win`.

Without SDL2 (no `play` command):

```sh
cargo build --release --no-default-features
```

Web player (builds the WASM bundle and starts a local server):

```sh
./build_web.sh
```

Run `gmvm <command> --help` for the options of each command.

## Hotkeys

| Key | Action |
| --- | --- |
| F1 | Qt6 overlay |
| F2 | Pause / resume |
| F3 | FPS overlay |
| F8 | Mute / unmute |
| F11 | Fullscreen |
| F12 | Screenshot (PNG) |
| Tab | Hold for 4x fast-forward |

Rebind them in the overlay or in `~/.config/gmvm/hotkeys.json`.

## Development

```sh
cargo test                                      # needs SDL2
cargo test --no-default-features                # headless
cargo run --example make_demo -- demo.win       # small demo archive, no game needed
```
