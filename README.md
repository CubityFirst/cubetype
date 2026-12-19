<img src="assets/icon.svg" width="64" height="64" alt="">

# CubeType

CubeType types out what's on your clipboard, one key at a time, for the
boxes that won't take a paste: password fields that block it, remote
desktops, virtual machine consoles, web forms that only listen for keys. It
lives in the system tray on Windows.

## Using it

- **Hotkey**: `Alt + Shift + V` types the clipboard where you're typing.
- **Tray**: click the icon and you have 3 seconds to click where the text
  should go. The icon counts down, then fills its lines in as it types.
- **Stop**: press `Esc`, the hotkey again, or *Stop typing* in the menu.
  Typing also stops if another window comes to the front, so the rest of
  the text doesn't go somewhere else.

Each character goes in as the key presses that make it on the target
window's keyboard layout (with Shift or AltGr as needed, and Caps Lock
taken out of the way), so it arrives like real typing. Characters the
layout has no key for, such as emoji, go in as Unicode. Line breaks are
typed as Enter and tabs as Tab.

Right-click the icon for *Settings…*: the hotkey (type it or press
*Record*), typing speed (*Slow* suits remote desktops and VMs that drop
keys), the tray countdown, and starting with Windows. Changes save as you
make them, to `%APPDATA%\CubeType\settings.toml`, which can also be edited
by hand.

## Installing

Download `cubetype.exe` from
[Releases](https://github.com/CubityFirst/cubetype/releases/latest). Run it
and it asks to install itself the first time. Saying
yes moves it to `%LOCALAPPDATA%\Programs\CubeType` (no administrator rights
needed), adds it to the Start menu, makes it start with Windows and lists it
in Settings › Apps, which is where you uninstall it. *Install* in its
settings does the same later, and `cubetype --install` does it from a
command line, e.g. to install a fresh build over the copy that's running.
Starting with Windows can be turned off in the settings.

Once installed, CubeType keeps itself up to date: it checks GitHub releases
half a minute after it starts and every 6 hours, downloads a newer version in
the background, and installs it when you choose *Restart to update* (in its
settings, or the tray menu once one's downloaded) or *Quit CubeType* from the
tray. Releases are signed, and CubeType checks the signature before
installing. Copies that aren't installed don't update.

## Building

`cargo build --release` makes `target/release/cubetype.exe`, a single file
to put anywhere and run. The settings window is the same file run as
`cubetype --settings`, drawn with [Rune](https://github.com/anomalyco/rune)
in keypulse's look, so the tray itself stays small while it's closed. Rune
needs a newer Rust than some machines have, so `rust-toolchain.toml` pins
the version it's built with. Only the parts of Rune the window uses are
built in, and text goes through Windows' own DirectWrite, which keeps the
.exe about half the size. Built with `--features tooling`, it can draw the
window headlessly, e.g. `cargo run --features tooling -- --settings --snap
out.png --scene recording --settle` (scenes: `recording`, `hotkey-taken`,
`not-installed`, `update-ready`; `--theme light` for light mode). The icon
in the .exe is
drawn by `build.rs` from the same code as the tray icon (`src/icon.rs`).

Windows doesn't let apps type into windows running as administrator unless
they run as administrator too, so start CubeType that way to type into
those.

## Releasing

Bump `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows,
and commit both. Then publish a release tagged `v` plus that version
(`v0.2.0`). The Release workflow refuses a tag that doesn't match, builds,
and attaches the exe, a zip of it and `latest.json`, which installed copies
read to update. It signs `latest.json` with the `CUBETYPE_UPDATE_SIGNING_KEY`
repository secret, made with Rune's `rune-update-sign keygen`; the public half
is `PUBLIC_KEY` in `src/update.rs`. Pre-releases get no `latest.json`, and a
release that has one is never re-signed: to fix a release, publish a new
version. Don't promote a pre-release to a full release either, as that
doesn't run the workflow; publish a new version instead.
