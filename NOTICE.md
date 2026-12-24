# Notices

Arak, copyright RMH Studios, is free software under the GNU General Public
License, version 3 or later. See `LICENSE`.

## In this repository

| What | From | Licence |
| --- | --- | --- |
| Engine manifests (`crates/arak-core/data/engines`, but for `x64-arak-*`) and the approach to running them | [Highball](https://github.com/gauthierpiarrette/highball) | GPL-3.0 |
| Which renderer and fixes games need (`games.json`, `recipes.json`), adapted and kept here since | [highball-db](https://github.com/gauthierpiarrette/highball-db) | CC0-1.0 |
| Anti-cheat status (`anticheat.json`) | [AreWeAntiCheatYet](https://github.com/AreWeAntiCheatYet/AreWeAntiCheatYet) | MIT, `data/LICENSE-anticheat.txt` |
| Steam client crates (`vendor/`) | [STEArMh](https://github.com/rmhstudios/steam) | MIT or Apache-2.0 |
| Epic test files (`crates/arak-core/tests/data`), generated with | [Legendary](https://github.com/derrod/legendary) | GPL-3.0 |
| Inter, DM Mono | [Inter](https://github.com/rsms/inter), [DM Mono](https://github.com/googlefonts/dm-mono) | OFL-1.1 |
| Icons, as a font | [Lucide](https://lucide.dev) | ISC |

Knowledge of Epic's services comes from Legendary and from Epic's own launcher.

The Rust libraries built into the app are listed with their licences in
`Arak.app/Contents/Resources/third-party-licences.txt`.

## Downloaded when you set Arak up

These are not part of Arak. Each comes from its own project, or from Highball's
builds or [ours](engine/LICENCES.md) of it, pinned by SHA-256, under its own terms: Wine (LGPL-2.1 or later),
DXMT (MIT, LGPL), DXVK (zlib), MoltenVK (Apache-2.0), winetricks (LGPL-2.1).

Apple's D3DMetal is Apple's property and used under the Game Porting Toolkit
licence, which Arak shows before it is used.

## Trademarks

Steam is a trademark of Valve Corporation, Epic Games of Epic Games, Inc., and
Mac, Metal and Rosetta of Apple Inc. Game names and artwork belong to their
owners. None of them endorse Arak.
