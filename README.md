<p align="center"><img src="packaging/macos/icon-1024.png" width="128" alt=""></p>
<h1 align="center">Arak</h1>
<p align="center">Windows games on Apple silicon: Steam, Epic and your own, in one native app.</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/library-night.jpg">
  <img src="docs/images/library-day.jpg" alt="The library, with a game to continue and covers from both stores">
</picture>

Arak runs Windows games on a Mac with Wine and turns their Direct3D into Metal.
It signs in to Steam and Epic, downloads the games you own, picks the graphics
layer each one needs, and starts it. The app is written in Rust and draws its
own interface with Metal; there is no browser engine or Electron inside.

## Install

You need a Mac with Apple silicon and macOS 14 or later.

1. Download `Arak-macos-arm64.dmg` from the
   [latest release](https://github.com/rmhstudios/arak/releases/latest) and drag
   Arak to Applications.
2. Open it. Builds are not notarized by Apple yet, so macOS refuses the first
   time: open **System Settings → Privacy & Security**, scroll down and choose
   **Open Anyway**.
3. Press **Set up Arak**. It installs Rosetta 2 if needed and downloads the
   engine (about 440 MB).

Every push to `main` becomes a release, and Arak offers it to you when it
starts.

## What it does

| | |
| --- | --- |
| **Steam** | Sign in with a QR code or a password. See what you own. Arak downloads games from Steam's servers itself, resumes them, updates them and repairs damaged files. |
| **Epic Games** | Sign in on Epic's own page. Arak downloads, updates, repairs and starts games without the Epic launcher. |
| **Everything else** | Drop an `.exe` or `.msi` on the window. EA, Ubisoft Connect, Battle.net and Rockstar install with one button. |
| **Graphics** | DXMT for Direct3D 10 and 11, Apple's D3DMetal for 11 and 12, DXVK for 9 to 11, WineD3D as the fallback. Chosen per game; change it when you know better. |
| **DLC** | See which DLC you own, choose what to install and add or remove it later. Arak says which of it the Mac version lacks, such as Repentance for The Binding of Isaac, and installs the Windows version that has it. |
| **Mods** | Find Steam Workshop mods on the game's page, or subscribe on Steam's. Arak downloads and updates them before the game starts. |
| **Compatibility** | What to expect of each game, from how it ran on your Mac, Steam's own tests under Wine and its anti-cheat. Known fixes are applied on first launch. |
| **Speed** | Msync, AVX through Rosetta, MetalFX in place of DLSS, a frame rate limit and Metal's performance display, per bottle. |
| **Looks** | Paper by day and Ember by night, following your Mac, or any of the other sixteen themes of [rmhstudios.com](https://rmhstudios.com). |

![A game's page: its DLC, what to expect, how it runs](docs/images/game.jpg)

![Settings, with the six light and twelve dark themes](docs/images/themes.jpg)

## Good to know

- **Rosetta 2 is required.** Windows games are x86 programs, and a native
  Wine would need a macOS permission that Apple does not give out. So the
  engine and the games run under Rosetta, while Arak itself is native.
- **Steam asks you to sign in twice.** Once in Arak, for your library and
  downloads. Once in the Windows version of Steam, which opens by itself the
  first time you play, because games need it for online play and copy
  protection. Tick “Remember me” there.
- **Steam for Mac can take its place.** With Arak's own engine (see below),
  switch it on under **Stores**. Games then use the Steam already on
  your Mac, which opens hidden and closes with the game. Sign in to it once
  yourself first.
- **There are several engines.** Arak starts with a proven one. Its own, built
  from source with thread handling in Rust, is newer and answers faster: in a
  Direct3D 11 test at 60 Hz, a key press showed after 75 ms instead of 125.
  Choose it in **Settings → Engines**. Your games stay when you switch.
- **D3DMetal has a licence of its own.** Apple's, which Arak shows you before a
  Direct3D 12 game needs it.
- **Some games will not work.** Kernel anti-cheat (Fortnite, Valorant, recent
  Call of Duty) refuses to run outside Windows, and Arak says so beforehand.
- **Steam's overlay is off.** It leaves some games black. Turn it on per bottle
  if you need Shift+Tab.
- **Not there yet:** Epic cloud saves and overlay, and Epic games that EA or
  Ubisoft install through their own launcher.
- After an update, macOS may ask again whether Arak may use the sign-ins it
  keeps in your keychain. That ends once builds are signed with a Developer ID.

## In the terminal

The app is also a command. Link it once:

```bash
sudo ln -s /Applications/Arak.app/Contents/MacOS/arak /usr/local/bin/arak
```

```bash
arak login steam                 # shows a QR code
arak library --refresh
arak install "Portal 2"          # Control-C pauses, the same command resumes
arak play "Portal 2"
arak play "Portal 2" --renderer dxvk
arak run ~/Downloads/setup.exe
arak bottle set Main --hud true --fps 60
```

`arak help` lists the rest. Data lives in `~/Library/Application Support/Arak`;
set `ARAK_HOME` to keep it elsewhere, on another disk for example.

## Build it

```bash
cargo build --release --target aarch64-apple-darwin
```

```bash
packaging/macos/bundle.sh 0.1.0
```

The second command leaves `Arak.app`, a disk image and a zip in `dist/`. The
core and the interface also build on Linux, which is enough to work on either.
[docs/development.md](docs/development.md) explains the layout, how releases
are numbered, and how to turn on notarization.

## Credits

Arak follows the path of [Highball](https://github.com/gauthierpiarrette/highball)
and uses its engine builds, next to [its own](engine). The heavy lifting is done by
[Wine](https://www.winehq.org), [DXMT](https://github.com/3Shain/dxmt),
[DXVK](https://github.com/doitsujin/dxvk),
[MoltenVK](https://github.com/KhronosGroup/MoltenVK) and Apple's Game Porting
Toolkit. [NOTICE.md](NOTICE.md) has the full list.

Arak is free software under the [GPL, version 3 or later](LICENSE). It is not
affiliated with Valve, Epic Games or Apple.
