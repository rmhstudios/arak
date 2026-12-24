# Arak's engine

Wine for games on Apple silicon, built from source. It is an Intel build that
runs under Rosetta, so nobody needs an Apple developer account.

| Part | Built from |
|---|---|
| Wine 11.0 | CodeWeavers' published CrossOver 26.3 sources, with the changes in [`patches`](patches) |
| FreeType, GnuTLS | Their projects' releases |
| SDL | libsdl.org |
| GStreamer | Its official macOS packages, cut down to what games' videos need |
| MoltenVK, DXVK | Their projects' releases |
| DXMT | Its release, except `d3d11.dll`: from source, with [`patches/dxmt`](patches/dxmt) |
| Wine Mono, Wine Gecko | WineHQ's releases |

[`inputs.json`](inputs.json) pins every download by checksum.

Apple's D3DMetal is not part of it. The app adds it from the public
[Game Porting Toolkit build](https://github.com/Gcenx/game-porting-toolkit) once
its user accepts Apple's licence.

## Building

The [Engine workflow](../.github/workflows/engine.yml) does this for every
change here. By hand, with everything going into `engine/build`:

1. `windows.sh` builds the DLLs and programs. Linux or a Mac, with mingw-w64.
2. `gstreamer.py` picks the video libraries. Any system with `bsdtar`.
3. `libraries.sh`, then `mac.sh`, build the Mac half. A Mac with Xcode, Rust,
   and Homebrew's `bison` and `mingw-w64`.
4. `pack.sh VERSION` joins them into three archives and a manifest.

Raise [`VERSION`](VERSION) with every change that ships: installed engines never
change.

## Publishing

Copy `x64-arak-VERSION.json` from the workflow's `engine-…` artifact to
`crates/arak-core/data/engines` and list it in `engine.rs`. When that reaches
`main`, `publish.sh` puts out the very archives that run built, then the app.

[`sync`](sync) is the part written in Rust: how threads wait for each other.
[`bench`](bench) is the Windows program that times it. [`checks/delay.sh`](checks/delay.sh)
measures how long a key press takes to change the screen.
