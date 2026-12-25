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
measures how long a key press takes to change the screen. With engine 2, on
GitHub's virtual Macs at 60 Hz, the median was:

| | Engine 2 | `ARAK_LOW_LATENCY=0` | Arak's first engine | The Mac itself |
|---|---|---|---|---|
| Direct3D 11 | 75 ms | 125 ms | 125 ms | 46 ms |
| OpenGL, drawn in software | 53 ms | 62 ms | 57 ms | 46 ms |

Mouse movements still get merged on the way: of 1,000 in two seconds, programs
saw about 260 to 300.

## The Mac's own Steam

Windows games can use the Steam that is installed on the Mac in place of the
Windows client. Nothing about it is changed. In a game, patch 1004 leads the
functions of `steamclient.dll` to lsteamclient, the bridge Valve wrote for
Proton. Its other half loads the library that Steam brings for Mac games.
[`steam`](steam) is what else games look for: a running `steam.exe`, its window
and its registry entries. It also waits until Steam has someone signed in.
All of it is packed as `arak-bridge`, which an engine works without.

[`checks/steam`](checks/steam) has a library with known answers to try this
without Steam, and a program that asks a real one.
