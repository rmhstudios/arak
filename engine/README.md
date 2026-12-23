# Arak's engine

Wine for games on Apple silicon, built from source. It is an Intel build that
runs under Rosetta, so nobody needs an Apple developer account.

| Part | Built from |
|---|---|
| Wine 11.0 | CodeWeavers' published CrossOver 26.3 sources, with the changes in [`patches`](patches) |
| FreeType, GnuTLS | The same sources |
| SDL | libsdl.org |
| GStreamer | Its official macOS packages, cut down to what games' videos need |
| MoltenVK, DXMT, DXVK | Their projects' releases |
| Wine Mono, Wine Gecko | WineHQ's releases |

[`inputs.json`](inputs.json) pins every download by checksum.

Apple's D3DMetal is not part of it: its licence does not let us pass it on.

## Building

The [Engine workflow](../.github/workflows/engine.yml) does this for every
change here. By hand, with everything going into `engine/build`:

1. `windows.sh` builds the DLLs and programs. Linux or a Mac, with mingw-w64.
2. `gstreamer.py` picks the video libraries. Any system with `bsdtar`.
3. `mac.sh libraries` and `mac.sh wine` build the Mac half. A Mac with Xcode,
   and Homebrew's `autoconf`, `bison` and `mingw-w64`.
4. `pack.sh VERSION` joins them into three archives and a manifest.

Raise [`VERSION`](VERSION) with every change that ships: installed engines never
change.

[`sync`](sync) is the part written in Rust: how threads wait for each other.
[`bench`](bench) is the Windows program that times it.
