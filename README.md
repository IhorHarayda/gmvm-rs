# gmvm-rs

<p>
  <img src="https://img.shields.io/badge/version-27.2.0%20(major%20release)-brightgreen" alt="Version 27.2.0 (major release)" />
  <img src="https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust" alt="Rust 1.87+" />
  <img src="https://img.shields.io/badge/edition-2024-blue" alt="Edition 2024" />
  <img src="https://img.shields.io/badge/targets-Linux%20%7C%20WASM%20%7C%20Termux-lightgrey" alt="Targets" />
</p>

A clean-room **GameMaker Studio 2** bytecode runtime written in Rust. It loads a game's original `data.win` / `game.unx` / `game.ios` archive and executes its GML bytecode natively—on desktop (SDL2 + `wgpu`), in the browser (WebAssembly), or headlessly for testing and profiling.

The primary target is **DELTARUNE**, with broader support for GMS2 bytecode revisions 13–17.

> [!NOTE]
> Unofficial project in active development. No game files or assets are included—you need your own legal copy of the game.
## Compatibility

| Target | Status | Notes |
| --- | --- | --- |
| **DELTARUNE Chapter 1–5** | Playable end-to-end | Verified through main & secret routes |
| **DELTARUNE Chapter 6** | Waiting release | Ready to test on day one |
| **Other GMS2 games (BC 13–17)** | Experimental | Native YYC exports are not supported |

## Screenshots

Running **DELTARUNE Chapter 3** natively in `gmvm-rs` (`wgpu` GPU-accelerated backend):

<table>
  <tr>
    <td align="center">
      <img src="docs/screenshots/ch3_tenna_results.png" alt="TV Time Results" width="420" /><br />
      <sub>TV Time Results (Tenna's game show)</sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/ch3_tv_board.png" alt="TV Time Board 2" width="420" /><br />
      <sub>TV Time Board 2 (island minigame)</sub>
    </td>
  </tr>
  <tr>
    <td align="center">
      <img src="docs/screenshots/ch3_sword_route.png" alt="Backstage Arcade" width="420" /><br />
      <sub>Backstage Arcade (Sword Route)</sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/ch3_backstage_susie.png" alt="Backstage Cutscene" width="420" /><br />
      <sub>Backstage cutscene &amp; dialogue rendering</sub>
    </td>
  </tr>
</table>

Running **DELTARUNE Chapter 4** natively in `gmvm-rs` (`wgpu` GPU-accelerated backend):

<table>
  <tr>
    <td align="center">
      <img src="docs/screenshots/ch4_gerson_battle.png" alt="Susie vs Gerson battle" width="420" /><br />
      <sub>Susie vs Gerson (Green Soul battle)</sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/ch4_third_sanctuary.png" alt="Third Sanctuary staircase" width="420" /><br />
      <sub>Third Sanctuary (stained-glass windows &amp; parallax)</sub>
    </td>
  </tr>
  <tr>
    <td align="center">
      <img src="docs/screenshots/ch4_roaring_prophecy.png" alt="Roaring prophecy panel" width="420" /><br />
      <sub>Roaring prophecy (shaders &amp; floor reflections)</sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/ch4_titan_battle.png" alt="Titan boss battle" width="420" /><br />
      <sub>Titan boss battle (multi-layer wings &amp; darkness)</sub>
    </td>
  </tr>
</table>

Running **DELTARUNE Chapter 5** natively in `gmvm-rs` (`wgpu` GPU-accelerated backend):

<table>
  <tr>
    <td align="center">
      <img src="docs/screenshots/ch5_finale_clash.png" alt="Chapter 5 sunset clash" width="420" /><br />
      <sub>Chapter 5 finale clash (sunset horizon &amp; afterimages)</sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/ch5_garden_trees.png" alt="The Garden of Hopes and Dreams" width="420" /><br />
      <sub>The Garden of Hopes and Dreams (falling petals &amp; purple grass)</sub>
    </td>
  </tr>
  <tr>
    <td align="center">
      <img src="docs/screenshots/ch5_finale_sunset.png" alt="Chapter 5 sunset finale cutscene" width="420" /><br />
      <sub>Chapter 5 finale cutscene (sunset parallax &amp; dialogue)</sub>
    </td>
    <td align="center">
      <img src="docs/screenshots/ch5_egg_tree.png" alt="Secret red tree room" width="420" /><br />
      <sub>Secret red tree room (Man behind the tree)</sub>
    </td>
  </tr>
</table>

## Features

- **Desktop Player (`play`)** — SDL2 window with `wgpu` GPU-accelerated rendering (Vulkan / Metal / DX12) and software fallback, Ogg Vorbis / WAV audio, gamepad support, and rebindable hotkeys.
- **Web Player (`serve`, `pack`)** — Self-contained WebAssembly build in `web/` with local HTTP server and single-bundle packager.
- **Native Decompiler (`decompile`)** — Exports `data.win` archives into GameMaker LTS 2026 `.yyp`/`.yy` projects or inspects individual scripts (`--only-code`).
- **Native Material Design 3 Launcher & In-Window Overlay (`gmvm-ui`)** — Pure Rust `egui` desktop launcher (5 live-switchable M3 dark themes, English/Ukrainian localization, and Termux:X11 `sdl2` + `egui_glow` support) plus a right-docked `F1` overlay rendered directly inside the game's `wgpu` window at 60–144 FPS.
- **Native GMPK v1 Support (`gmpk`)** — Streaming `.gmpk` archive packing, inspection, verification, and extraction directly in Rust.
- **Headless Runner (`run`)** — Deterministic automated runs, input replays, PNG frame dumps, and performance profiling without a window.
- **Save Converter (`saves`)** — Convert between Web player JSON save backups and native PC save files.
- **Archive Inspection (`info`, `disasm`, `call`)** — Inspect chunks, disassemble GML bytecode, and invoke scripts directly from the CLI.

## Requirements

- **Rust 1.87+** (edition 2024)
- **SDL2** development libraries for the desktop player (`libsdl2-dev` on Debian/Ubuntu, `sdl2` on Arch/Fedora)
- *Optional:* `wasm32-unknown-unknown` target + `wasm-bindgen-cli` for the Web player

## Build & Run

```sh
cargo build --release

# Open the native Material Design 3 launcher (when no data.win is next to the binary)
./target/release/gmvm

# Or launch a DELTARUNE installation directory directly
./target/release/gmvm /path/to/DELTARUNE

# Or run a specific data.win with custom scale and volume
./target/release/gmvm play /path/to/data.win --scale 2 --volume 80%
```

Keep the game's sidecar files and folders (`audiogroup*.dat`, `mus/`, `lang/`) next to `data.win`.

**Headless / CLI-only build (no SDL2 required):**

```sh
cargo build --release --no-default-features
```

**Web player (builds the WASM bundle and starts a local server):**

```sh
./build_web.sh
```

Run `gmvm <command> --help` to see all options for any subcommand.

## Default Hotkeys

| Key | Action |
| --- | --- |
| `F1` | Toggle in-game overlay |
| `F2` | Pause / resume |
| `F3` | FPS overlay |
| `F8` | Mute / unmute |
| `F11` | Toggle fullscreen |
| `F12` | Save screenshot (PNG) |
| `Tab` | Hold for 4x fast-forward |

Hotkeys can be rebound in the launcher or in-game `F1` overlay, or edited directly in `~/.config/gmvm/hotkeys.json`.

## Development & Testing

```sh
cargo test                                # Full suite (requires SDL2)
cargo test --workspace --no-default-features # Headless unit & integration tests
cargo run --example make_demo -- demo.win # Generate a small test archive (no game files needed)
```

## Disclaimer

`gmvm-rs` is an independent, clean-room implementation and is not affiliated with or endorsed by YoYo Games, Opera, or Toby Fox. All trademarks and game assets belong to their respective owners.


The decompiler's AST design was informed by Underanalyzer (UnderminersTeam).
