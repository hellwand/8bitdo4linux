# 8bitdo4linux

Linux daemon, socket and CLI for 8BitDo controllers (first model: **Ultimate 2 Wireless**).

Step 1 (this version): the controller's battery, connected through its **2.4 GHz dongle**, shows up
in UPower, and therefore in desktop battery widgets, as a gaming-input device. Bluetooth already
works through bluez and is ignored. Later steps build on the same daemon and socket: profiles and
settings, firmware update, a GTK4/libadwaita desktop app.

## How it works

```
controller --2.4G--> dongle (2dc8:310b) --hidraw (vendor config interface)--> daemon (root)
                                                                                |-- uhid: virtual Game Pad + Battery Strength
                                                                                |       -> kernel power_supply -> UPower "gaming-input"
                                                                                '-- /run/8bitdo4linux/8bitdo4linux.sock (JSON lines)
                                                                                        -> CLI, later the desktop app
```

- The dongle is `2dc8:6013` while no controller is linked and `2dc8:310b` while linked (the hidraw
  node changes at every switch). The daemon watches kernel uevents and rescans sysfs; it finds the
  config channel by its report descriptor (usage page 0xFF7A).
- The battery comes from the vendor command `21 01` (the only thing step 1 ever sends to the
  controller). The reading jumps by +-4 between reads, so a sample is the median of three reads two
  seconds apart; one sample per 60 s and one right when the controller appears.
- UPower types a battery by the udev properties of the sibling input device. The virtual device is a
  HID Game Pad (2 buttons, 2 axes, never pressed or moved) plus Battery Strength, so udev sets
  `ID_INPUT_JOYSTICK` and UPower lists it as `gaming-input`.
- Games must not see this fake pad: `packaging/udev/72-8bitdo4linux.rules` makes its nodes root-only,
  removes the `uaccess` tag and sets `LIBINPUT_IGNORE_DEVICE=1`.
- One worker thread owns all device I/O; profile, settings, macro and rumble commands run through
  it and pause battery polling. Every write is read back and compared (`verified` in the result);
  a missing acknowledgement stops the operation, nothing is retried.
- Over the USB cable the status reply is untested: without a reply the device is listed without a
  percentage and no virtual battery is created. Dongle vs cable cannot be told apart by the
  read-only query, so `connection` is `unknown` in this version.

## Socket and access

`/run/8bitdo4linux/8bitdo4linux.sock`, JSON lines, specified in [docs/socket-protocol.md](docs/socket-protocol.md).
The socket file is world-connectable; each connection is checked with SO_PEERCRED:

1. uid 0 is allowed;
2. a user with an **active, local** (`Remote=false`) session on a seat in logind is allowed
   (an ssh login is not);
3. optionally members of a group: `daemon --group NAME` or `EIGHTBITDO4LINUX_GROUP` (off by default).

Everyone else gets one `access_denied` error line.

## CLI

```
8bitdo4linux status [--json]      # via the daemon
8bitdo4linux status --direct      # one raw read of the hidraw, no daemon (root: it must hold the input nodes open)
8bitdo4linux watch                # state events as JSON lines
8bitdo4linux refresh              # sample now
8bitdo4linux profile list|active  # slots, names, active slot
8bitdo4linux profile activate 1|none [--persist]   # switch the active slot (until power-off; --persist saves it to flash)
8bitdo4linux profile get 0 [--json]        # one slot (or `all`)
8bitdo4linux profile set 0 '<Slot JSON>'   # write a slot; `profile delete 0` clears it
8bitdo4linux settings set 0 '{"sticks":{"left_start":38}}'   # JSON merge patch on a slot
8bitdo4linux settings led get|dynamic|hotwheel|custom|off
8bitdo4linux macro upload 0 1 jump P1 jump.ini   # slot index name trigger file; `macro read 0 1`
8bitdo4linux rumble test 128 128 500   # left, right (0-255), ms
8bitdo4linux calibrate run both    # guided: start, rotate sticks + press triggers, Enter, save
8bitdo4linux calibrate start sticks|triggers|both; ... calibrate save; ... calibrate abort
8bitdo4linux reset [--yes]         # all profiles, macros, motion and lighting; NOT the stick calibration
# the device commands take --json (raw result) and --device <id> (several controllers)
8bitdo4linux daemon [--group G] [--no-uhid] [--socket PATH]
```

## Calibration

`calibrate run both` starts the controller's calibration (keep the sticks released for a few
seconds), asks you to rotate both sticks fully several times and press both triggers fully, then
saves on Enter. While it runs the daemon refuses other commands for that controller; a session
without save ends after 120 s. **Calibration replaces the factory centres and nothing restores
them; a bad calibration is fixed by calibrating again.** `calibrate abort` only ends the daemon's
session: the controller may stay in calibration mode until saved or power-cycled. Alternative on
the controller itself: hold LB+RB+View+Menu for more than 7 s, rotate the sticks, press the
triggers, press the combo again briefly.

`reset` returns slots, macros, motion and lighting to the never-written state of a new controller
(details in docs/profile-protocol.md); it uses only normal profile writes, never the firmware's
factory commands.

## Desktop app

`8bitdo4linux-app` (GTK4 + libadwaita) is a client of the daemon socket. It lists the connected
controllers and, per controller, edits the three profiles: button mapping (click a button on the
controller picture), sticks and triggers, vibration, lighting, motion control and macros (import of
the vendor app's `.ini` files). It can also calibrate sticks and triggers, test vibration and reset
the controller. Settings pages are edited locally and written with **Apply** (or dropped with
**Revert**); a dot in the sidebar marks unsaved changes. A slot that was never written is edited
from the factory defaults and created ("Profile N") by its first Apply. Lighting and motion belong to
the controller, not to a profile slot. The controller picture (front, back and top view; artwork and
generator in `crates/app/data/art`) lights the LED of the active profile.

To try it without hardware or root, run the mock daemon, which keeps a profile set in memory:

```
EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --example mock_daemon
EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --bin 8bitdo4linux-app
```

![Buttons page](docs/screenshots/buttons.png)

## Install (Arch)

```
cd packaging/arch && makepkg -f && sudo pacman -U 8bitdo4linux-*.pkg.tar.zst
sudo udevadm control --reload
sudo systemctl enable --now 8bitdo4linux.service
upower -e | grep -i hid; upower -i <that path>
```

## Layout

- `crates/proto`: pure protocol (framing, CRC-16/MODBUS, command builders, reply parsers), no I/O
- `crates/daemon`: the `8bitdo4linux` binary (daemon, socket, CLI, uhid, hidraw, logind)
- `crates/app`: the `8bitdo4linux-app` desktop app and a mock daemon (`examples/mock_daemon.rs`)
- `packaging/`: systemd unit, udev rule, PKGBUILD

## Attribution

The uhid battery device follows [bolt-uhid](https://github.com/SuchAFuriousDeath/bolt-uhid) by
Tomáš Procházka (MIT OR Apache-2.0); see `third-party/bolt-uhid-LICENSE-MIT`. The protocol notes come
from our own reverse engineering of the Ultimate 2 Wireless.

## License

GPL-3.0-or-later.
