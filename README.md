# ssct

**Website:** https://klatooine.github.io/ssct/

A small, native companion for **SteelSeries wireless headsets on Linux**: the things the Windows
software does that your desktop doesn't. Built with Rust, GTK4 and libadwaita. Developed on the
Arctis Nova 7 with CachyOS + Hyprland; other headsets supported by
[HeadsetControl](https://github.com/Sapd/HeadsetControl) should work for the features they expose.

<p align="center">
  <img src="site/screenshots/ssct-light.png" width="300" alt="ssct in light mode">
  <img src="site/screenshots/ssct-dark.png" width="300" alt="ssct in dark mode">
</p>

- **Output autoswitch.** Turn the headset on and it becomes the default sound output; turn it off
  and your previous output comes back. (The USB dongle keeps its sound card alive while the
  headset is off, so PipeWire alone can't see this.)
- **ChatMix.** The ChatMix dial balances chat apps (Discord, Mumble, ...) against everything else.
- **Status.** Battery level, charging state, live ChatMix position, power state.
- **Equalizer presets.** Pick the headset's built-in presets, with a preview of the curve.
- **Sidetone** and **auto power-off**.
- A **tray icon** (StatusNotifierItem) with quick toggles. Close the window and it keeps running.

## Install

```bash
git clone https://github.com/klatooine/ssct
cd ssct
./install.sh            # installs dependencies, builds, installs to ~/.local, enables the service
```

`install.sh` installs everything ssct needs with your package manager (pacman, apt, dnf or zypper; it
asks before running sudo), checks the versions, builds a release binary and installs the binary, desktop
entry, icon and systemd user unit. It then enables `ssct.service`, so ssct starts in the tray every time
you log in, and starts it right away (see [Autostart](#autostart)). Options: `--yes` (don't ask),
`--no-deps` (skip the package manager), `--deps-only`, `--no-service` (install but don't enable the
service), `--uninstall`, and `PREFIX=/some/dir ./install.sh`.

What it installs, if you'd rather do it yourself:

| | Arch / CachyOS | Debian / Ubuntu | Fedora |
|---|---|---|---|
| Build tools | `gcc make pkgconf` | `build-essential pkg-config` | `gcc make pkgconf-pkg-config` |
| Rust 1.92+ | `rust` | via [rustup](https://rustup.rs) | `cargo rust` |
| GTK 4.10+ / libadwaita 1.6+ | `gtk4 libadwaita` | `libgtk-4-dev libadwaita-1-dev` | `gtk4-devel libadwaita-devel` |
| `pactl` | `libpulse` | `pulseaudio-utils` | `pulseaudio-utils` |
| HeadsetControl 3.0+ | `headsetcontrol` | built from source | `headsetcontrol` |

openSUSE uses the Fedora package names. You also need a PipeWire (with `pipewire-pulse`) or PulseAudio
session.

- **Rust:** if your distro's Rust is older than 1.92 (Debian and Ubuntu), the script installs a current
  toolchain with [rustup](https://rustup.rs) into `~/.cargo`, after asking.
- **HeadsetControl:** where there's no package (Debian, Ubuntu), the script builds
  [HeadsetControl](https://github.com/Sapd/HeadsetControl) from source (needs `cmake git g++ libhidapi-dev`)
  and installs it to `/usr/local` with its udev rules in `/etc/udev/rules.d`. Those rules let ssct talk to
  the headset without root; replug the dongle afterwards.
- Tested on fresh Arch, Debian 13, Fedora and openSUSE Tumbleweed. Ubuntu 24.04 ships libadwaita 1.5,
  which is too old; use 24.10 or newer.

Arch package (AUR-style): `cd packaging/arch && makepkg -si`.

Uninstall: `./install.sh --uninstall` stops and disables the service and removes ssct (add the same
`PREFIX=` you installed with, if any). Your settings in `~/.config/ssct` are kept. Without the script:
`systemctl --user disable --now ssct.service`, then
`make uninstall PREFIX=~/.local UNITDIR=~/.local/share/systemd/user`.

## Run

```bash
ssct                    # window + tray
ssct --background       # tray only
ssct daemon             # headless: autoswitch + ChatMix only
ssct status [--json]    # print battery / ChatMix and exit
```

Running `ssct` while the service is running opens the window of the running instance.

### Autostart

`install.sh` enables the systemd user unit `ssct.service`, which runs `ssct --background` (tray,
autoswitch and ChatMix) as part of your graphical session and restarts it if it crashes.

```bash
systemctl --user status ssct.service     # is it running?
journalctl --user -u ssct.service        # logs
systemctl --user disable --now ssct.service
```

The unit starts with `graphical-session.target`. GNOME, KDE Plasma and Hyprland started through
[uwsm](https://github.com/Vladimir-csp/uwsm) reach it; if `install.sh` warns that the target isn't
active, your session doesn't, so disable the service and use your compositor's autostart instead, e.g.
on Hyprland: `exec-once = ssct --background`.

Use only one of the two, and remove an older `exec-once = ssct` line if you switch to the service. If you
have other scripts that switch the default sink, disable them.

## How it works

`ssct` polls `headsetcontrol` about 2.5 times a second. The headset reports battery
status `UNAVAILABLE` while off; that flip is the power event. On power-on it sets the headset sink
(matched by name, `SteelSeries` by default) as the default output; PipeWire moves streams that
follow the default. ChatMix sets per-application stream volumes through `pactl` (chat apps are scaled by the chat gain,
everything else by the game gain; centered = both 100%), and resets them to 100% when the
headset turns off or ChatMix is disabled.

Settings live in `~/.config/ssct/config.toml`. Sidetone, auto-off and EQ preset are only pushed to
the headset once you set them, and are re-applied every time it powers on (the headset can't
report these values back, so ssct remembers them).

```toml
autoswitch = true
restore_output = true
chatmix = true
chatmix_invert = false      # flip the dial direction
chat_apps = ["discord", "vesktop", "mumble"]
sink_match = "SteelSeries"  # substring of the PipeWire sink name
```

Logs: `RUST_LOG=ssct=debug ssct`.

## Languages

ssct follows your system language and falls back to English. It ships English and Spanish. To try
another language: `LANGUAGE=es ssct`.

To add a translation, copy `i18n/es.toml` to `i18n/<code>.toml`, translate the right-hand side, and add
the file to `CATALOGS` in `src/i18n.rs`. `cargo test` fails if a translation is missing a string.

## Limitations

- Needs `headsetcontrol` for the HID side, so supported features follow what it knows.
- ChatMix is per-app volume balancing, not a Sonar-style virtual mixer. It overwrites per-app
  volumes while the headset is on.
- If the headset is already the default output when it powers on, there's no previous output to
  restore.

## Development

```bash
cargo run
cargo test
```

The project page (`site/`) is published to GitHub Pages by `.github/workflows/pages.yml` on every push
to `main` that touches it.

## License

[MIT](LICENSE)
