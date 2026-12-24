# Working on Arak

## Layout

| Path | What is in it |
| --- | --- |
| `crates/arak-core` | Everything that is not interface: engines, bottles, Wine, Steam, Epic, compatibility, updates. `core::Core` ties it together. |
| `crates/arak` | The app. `cli.rs` is the command line, `ui/` the window. Without a command it opens the window. |
| `vendor` | The Steam client crates from rmhstudios/steam. |
| `packaging` | The app bundle, disk image and licence list. |

The interface is [egui](https://github.com/emilk/egui) on wgpu. It repaints on
input and when a task reports progress, and is idle while a game runs. Views
read `ui::backend::State` and start work through `ui::backend::Backend`; nothing
in a view blocks or reads the disk. Type, spacing and motion live in
`ui/theme.rs`, and the colours, which are the themes of rmhstudios.com, in
`ui/palettes.rs`. Motion is short, and off when macOS is set to reduce it.

## Trying things

```bash
ARAK_HOME=/tmp/arak ARAK_NO_KEYCHAIN=1 cargo run -- --page settings
```

`ARAK_HOME` keeps your real data out of it, `ARAK_NO_KEYCHAIN` leaves the
keychain alone, and `ARAK_LOG=debug` says more.

The tests that talk to Steam and Epic need the network and run only when asked:

```bash
cargo test -p arak-core -- --ignored --nocapture --skip steam_account_live
```

`steam_account_live` signs in for real. CI runs it on pull requests from this
repository once these repository secrets exist, and skips it until then:

| Secret | Value |
| --- | --- |
| `STEAM_USERNAME` | The account name used to sign in |
| `STEAM_PASSWORD` | Its password |
| `STEAM_SHARED_SECRET` | `shared_secret` of its Steam Guard authenticator, in base64 |

Use an account made for this, with nothing of value on it. Anyone who can push a
branch here can change the workflow and read them.

## Releases

`release.yml` runs on every push to `main`. It takes the last `v*` tag and adds
one to the patch number. For a new minor or major version, raise `version` in
`Cargo.toml`; the higher of the two wins. The app is told its version at build
time through `ARAK_VERSION`.

A release holds `Arak-macos-arm64.dmg` for people, and `Arak-macos-arm64.zip`
with `SHA256SUMS` for the updater, which looks for exactly those names.

GitHub's Macs are slow to come by, so the release takes one only to build, sign
and pack. Linux does the linting, the Mac code included, and runs the tests.

Pull requests build the same way and use two more Macs, which no release waits
for. One runs the tests. The other takes the packed app and sets it up: the
engine, a bottle, a Windows command, the Steam client, and pictures of the app
(the `engine-run` artifact).

## Signing and notarization

Without secrets the app is signed ad hoc. To have it signed and notarized, add
these repository secrets:

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATE` | A “Developer ID Application” certificate with its key, exported as `.p12` and encoded with `base64` |
| `MACOS_CERTIFICATE_PASSWORD` | The password of that file |
| `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD` | The account that notarizes, its team, and an app-specific password |

## What Arak knows about games

What a game's page says comes from these, best first:

1. How long it ran on this Mac, from `settings.json`.
2. `crates/arak-core/data/anticheat.json`, the anti-cheat each game uses.
3. Steam's product info, read with the library: Steam tests Windows games under
   Proton, its Wine, for SteamOS. It also names the processors a Mac version is
   for, and which DLC has none.

`games.json` adds the renderer and arguments a game needs, `recipes.json` the
fixes applied before its first launch. Both are Arak's own to edit; nothing is
fetched. Give a recipe a `tip` only when the player has to know or do something.

`steam_dlc_live` checks the reading of product info against Steam.

## Updating the engine

Engines are the JSON files in `crates/arak-core/data/engines`, in Highball's
manifest format. Add the new file, keep the old one while bottles may still use
it, and check with `arak engine install <id>`. For our own engine see
[engine/README.md](../engine/README.md).
