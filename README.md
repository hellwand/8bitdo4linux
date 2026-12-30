# 8bitdo4linux

Configure 8BitDo controllers on Linux, without the vendor's Windows software. First model:
**Ultimate 2 Wireless** (2.4 GHz dongle or USB cable).

- **Battery in your desktop:** the controller's battery shows up in UPower, and so in desktop battery
  widgets, as a gaming-input device.
- **Profiles:** edit all three profile slots (button mapping incl. the back paddles and L4/R4, sticks and
  triggers, vibration, lighting colors, macros) and switch the active profile, or no profile, from
  the PC.
- **More profiles on the computer:** keep and edit as many as you like, also without the controller,
  and put one on the controller when you need it; import and export them as files.
- **Backup:** save everything the controller holds, with all macros, in one file and restore it, in the app or on
  the command line.
- **Macros:** record them from the controller or build them step by step, put them on any button, and
  keep any number of them on the computer.
- **Lighting:** the stick ring effect, its colors on color wheels or typed as hex values, brightness, Fire Ring speed (the
  picture of the controller shows it turning), and each of the 24 lights for the Custom effect.
- **D-input mode:** battery and live view there too; settings need X-input mode ([Modes](#modes-of-the-controller)).
- **Controller settings:** motion control, a vibration test per motor from the controller, guided stick and trigger
  calibration and a reset to defaults (page Maintenance in the app).
- **Firmware:** compare what runs on the controller and the dongle with 8BitDo's original, and install a newer or older
  original ([Firmware](#firmware)).
- **Extra functions**, only if you want them: another switch-off time, the brightness of the Home LED, and new effects for
  the lights around the sticks. They change 8BitDo's firmware, at your own risk ([Extra functions](#extra-functions)).
- **Desktop app** (GTK4/libadwaita), a **command line** and a documented **socket** for your own tools.

Unofficial: 8BitDo is a trademark of its owner; this project is not affiliated with it. The protocol
comes from our own reverse engineering; writes are read back and verified, and the firmware's factory
commands and the one that starts the bootloader are never sent.

![The Buttons page in a dark theme: the controller picture and the list of buttons, each with its own dropdown](docs/screenshots/buttons-dark.png)

<p align="center">
<img src="docs/screenshots/overview.png" width="47%" alt="The Overview page in a dark theme: the controller picture with name, connection and battery, the active profile, firmware and serial">
&nbsp;&nbsp;&nbsp;
<img src="docs/screenshots/sticks.png" width="47%" alt="The Sticks and Triggers page in a light theme: live stick views, dead zone, outer limit and invert switches">
</p>

<p align="center">
<img src="docs/screenshots/profiles-dark.png" width="47%" alt="The Profiles page in a dark theme: the factory default and the three slots on the controller, below them the profiles and macros that are only on this computer">
&nbsp;&nbsp;&nbsp;
<img src="docs/screenshots/lighting.png" width="47%" alt="The Lighting page in a dark theme: the controller picture with the lit stick rings and the effect on the left, color wheels for ring and background, brightness and speed on the right">
</p>

## Modes of the controller

In 2.4 GHz mode a button held while switching on selects how the controller appears to the PC. To change it,
hold Home until the controller is off, then switch it on again:

| Mode | Switch on with | Good for | With this project |
|---|---|---|---|
| **X-input** | Home alone | almost all games, vibration | everything: battery, live view, all settings |
| **D-input** | B held + Home | games and tools that use motion (gyro), or P1, P2, L4 and R4 as buttons of their own | battery and live view; settings can only be read and changed in X-input mode |

The profile set up in X-input mode, with its mappings and macros, also acts in D-input mode. P1, P2, L4 and R4 are
buttons of their own there only while they are set to "Disabled", as from the factory. D-input mode was tested with
the dongle only, not over the cable or Bluetooth.

## How it works

```
controller --2.4G--> dongle --hidraw (vendor config interface)--> daemon (root, system service)
                                                                    |-- uhid: virtual Game Pad + Battery Strength
                                                                    |       -> kernel power_supply -> UPower "gaming-input"
                                                                    '-- /run/8bitdo4linux/8bitdo4linux.sock (JSON lines)
                                                                            -> CLI, desktop app, your tools
```

- The dongle is `2dc8:6013` while no controller is linked and `2dc8:310b` while linked (the hidraw
  node changes at every switch). The daemon watches kernel uevents and finds the config channel by
  its report descriptor (usage page 0xFF7A). Dongle and cable are told apart by the vendor command
  `05 08`.
- In D-input mode the dongle is `2dc8:6012`, a gamepad without the vendor interface. The daemon only reads its
  input reports: a moment of them for the battery, once per minute, and all of them only while a client
  uses `input watch`. It sends nothing.
- The dongle answers a vendor command only after the controller's input reports have been read; if
  no program reads them, it stalls and the controller drops the link and powers off. The daemon
  therefore keeps the controller's input devices open and drains them; games still get every event.
- The battery comes from the vendor command `21 01`. The firmware smooths the value itself; the
  daemon takes the median of three reads, once per minute and right when the controller appears.
- UPower types a battery by the udev properties of the sibling input device. The virtual device is a
  HID Game Pad (never pressed or moved) plus Battery Strength, so UPower lists it as `gaming-input`.
  Games must not see this fake pad: `packaging/udev/72-8bitdo4linux.rules` makes its nodes root-only,
  removes the `uaccess` tag and sets `LIBINPUT_IGNORE_DEVICE=1`.
- `input watch` (the app's live stick view) opens its own reader of the gamepad evdev node only
  while a client subscribes and streams the positions games see, normalised and rate-limited.
- One worker thread owns all device I/O; profile, settings, macro and rumble commands run through
  it and pause battery polling. Every write is read back and compared (`verified` in the result);
  a missing acknowledgement stops the operation, no write is retried.
- Over Bluetooth the controller works through bluez as usual; the daemon does not manage it.

## Socket and access

`/run/8bitdo4linux/8bitdo4linux.sock`, JSON lines, specified in [docs/socket-protocol.md](docs/socket-protocol.md).
The socket file is world-connectable; each connection is checked with SO_PEERCRED:

1. uid 0 is allowed;
2. a user with an **active, local** (`Remote=false`) session on a seat in logind is allowed
   (an ssh login is not), for as long as that session is active;
3. optionally members of a group: `daemon --group NAME` or `EIGHTBITDO4LINUX_GROUP` (off by default).
   Members need no local session, so they also have access over ssh and from scripts.

Everyone else gets one `access_denied` error line.

## CLI

```
8bitdo4linux status [--json]      # via the daemon
8bitdo4linux status --direct      # one raw read of the hidraw, no daemon (root: it must hold the input nodes open)
8bitdo4linux watch                # state events as JSON lines
8bitdo4linux input [--device ID]  # live sticks (-1..1), triggers (0..1) and buttons as JSON lines, max 30/s
8bitdo4linux input --motion       # also rotation (degrees/s) and acceleration (g); only in D-input mode
8bitdo4linux refresh              # sample now
8bitdo4linux profile list|active  # slots, names, active slot
8bitdo4linux profile activate 1|none [--persist]   # switch the active slot (until power-off; --persist saves it to flash)
8bitdo4linux profile get 0 [--json]        # one slot (or `all`)
8bitdo4linux profile set 0 '<Slot JSON>'   # write a slot; `profile delete 0` clears it (if it was the active one, the controller switches to the factory default)
8bitdo4linux settings set 0 '{"sticks":{"left_start":38}}'   # JSON merge patch on a slot
8bitdo4linux settings set 0 '{"hotwheel":{"speed":9}}' --live        # use it at once, save it 5 s after the last such change
8bitdo4linux settings set 0 '{"hotwheel":{"speed":9}}' --no-commit   # use it until power-off; `settings commit` saves it
8bitdo4linux settings led get|dynamic|hotwheel|custom|off
8bitdo4linux settings switch-off get|set 30|set never|default   # when the controller switches itself off; needs an extra function, see "Extra functions"
8bitdo4linux settings home-led get|set 40|default   # brightness of the Home LED in percent; needs an extra function, see "Extra functions"
8bitdo4linux settings rings get|set comet --speed 20 --color ff6000|off   # effects for the stick rings; needs an extra function, see "Extra functions"
8bitdo4linux macro upload 0 1 jump P1 jump.ini   # slot index name trigger file; `macro read 0 1`
8bitdo4linux macro delete 0 1     # slot index
8bitdo4linux rumble test 128 128 500   # left, right (0-255), ms
8bitdo4linux calibrate run both    # guided: start, rotate sticks + press triggers, Enter, save
8bitdo4linux calibrate start sticks|triggers|both; ... calibrate save; ... calibrate abort
8bitdo4linux firmware              # versions of controller and dongle
8bitdo4linux firmware --compare    # is it 8BitDo's original firmware? (only reads; see "Firmware")
8bitdo4linux firmware install file.dat              # checks whether this 8BitDo firmware could be installed, changes nothing
8bitdo4linux firmware install file.dat --confirm    # installs it, see "Installing firmware"
8bitdo4linux firmware install file.dat --with switch-off   # the same with an extra function of ours in it (--with can be repeated); see "Extra functions"
8bitdo4linux firmware recover [file.dat] [--confirm]   # for a controller that does not start any more, see "Repairing a controller"
8bitdo4linux reset [--yes]         # all profiles, macros, motion and lighting; NOT the stick calibration
8bitdo4linux backup all.json       # all profiles with their macros, the active one and the LED effect; never replaces a file
8bitdo4linux restore all.json      # shows what would be replaced (as does --dry-run); --confirm writes it
# the device commands take --json (raw result; not backup and restore) and --device <id> (several controllers)
8bitdo4linux daemon [--group G] [--no-uhid] [--socket PATH]
```

## Calibration

`calibrate run both` starts the controller's calibration (keep the sticks released for a few
seconds), asks you to rotate both sticks fully several times and press both triggers fully, then
saves on Enter. While it runs the daemon refuses other commands for that controller; a session
without save ends after 120 s. **Calibration replaces the factory centres and nothing restores
them; a bad calibration is fixed by calibrating again.** `calibrate abort` only ends the daemon's
session: the controller may stay in calibration mode until saved or power-cycled. It works over the
cable and the 2.4 GHz dongle. Alternative on the controller itself: hold LB+RB+View+Menu for 8 s
(the status LED blinks), rotate the sticks, press the triggers, press the combo again briefly.

`reset` returns slots, macros, motion and lighting to the never-written state of a new controller (details in
docs/profile-protocol.md); it uses only normal profile writes, never the firmware's factory commands. The settings of
["Extra functions"](#extra-functions) stay: `settings switch-off default` and `settings home-led default` remove theirs,
and the lighting effect that `reset` sets ends the ring light.

## Backup

`backup` and `restore`, or "Backup" on the page Maintenance in the app, save and restore all three profiles with their
macros, which of them is active, and the lighting effect. The file ([docs/backup-file.md](docs/backup-file.md)) is the
same for both. It has no pairings, no calibration, no settings of extra functions, no serial numbers or addresses.

- The controller has separate profiles for 2.4 GHz (also used with the cable) and Bluetooth. A backup has those of the
  position its switch is in: make one for each. Restoring one over the profiles of the other position is possible;
  the app asks, and the command line wants `--other-store`.
- Macros can only be read and saved at 2.4G. A backup made at BT names the macros that it lacks.
  Replacing a profile at BT deletes its macros, and no copy can have them: they are named before you confirm.
- Before anything is written, the whole file is checked, and you see what is replaced by what. The app offers to
  keep copies of the replaced profiles on this computer. The command line saves everything the controller holds in
  `~/.local/share/8bitdo4linux/backups` first, unless you add `--no-copy`; that file can be restored like any other.
- If restoring is interrupted, a profile that is not complete is empty or shows its missing macros as incomplete. You
  are told which profiles are done. Restore the same file again to repair the others.

## Firmware

`firmware` shows the versions of the controller and the dongle. `firmware --compare` reads checksums of the firmware that
runs on them and compares them with 8BitDo's own, for controller 1.09 and 1.10 and dongle 1.04 and 1.06. It changes nothing
and takes a second or two.

"matches the original 1.10" means that every part of it is the same. It is no proof: a modified firmware could give
false answers. The controller has a second chip for sticks, triggers and lights, and what runs on that cannot be
compared. If you switch the controller off within about 20 seconds after a comparison over the dongle, the computer
notices it only when these are over. Tried with controller 1.10 and dongle 1.06, over the dongle and with the cable.

### Installing firmware

Tried with one controller, from 1.10 to 1.09 and back; each took about 20 seconds. **It was not tried on a real dongle
yet**, only on a simulated one, and a dongle that does not start any more has no known way back. For the dongle, better use
8BitDo's own page <https://web.8bitdo.com>, which works on Linux too.

`firmware install <file>` takes an unmodified `.dat` file of 8BitDo: controller 1.09 or 1.10, dongle 1.04 or 1.06. Any
other file is refused. The command does not download anything; the desktop app does (page Firmware). Without `--confirm` it only checks everything and shows the result.

- Controller: connect it with the USB cable. It is never updated over the dongle. Its battery needs 50 % or more: if the
  cable slips while the chip for sticks, triggers and lights is written, only the battery can finish that.
- Dongle: plug it in and leave the controller switched off.
- Make a backup of your profiles, save settings that you are only trying, and close other programs that talk to the controller,
  like Steam or 8BitDo's page. The computer must not go to sleep.
- The same or an older version needs `--allow-same-or-older`. If the installed firmware is not a known original
  (or one with [extra functions](#extra-functions)), `--allow-modified` is needed.

The new firmware goes into a free part of the memory while the old one runs, and is read back completely. Until then
Ctrl-C, a pulled cable or a crash leave the old firmware as it is, and the next try goes on from there. When
"installing" shows up, nothing can stop it any more: leave everything connected and press nothing on the controller
until the result is there. The device gets a minute to come back. At the end the firmware that runs is compared with the
file. If something went wrong, the message says what state the device is in and what to do. If there is no message, look
with `firmware --compare`.

If the controller does not start any more after that, see the next part. For the dongle no such way is known.

If the message says that the firmware is damaged, do not switch the device off, and install the file again at once.

### Extra functions

With an extra function the controller does not run 8BitDo's firmware any more, but 8BitDo's with small changes of this
project in it. Install it only if you accept that risk: if the controller does not start with it, the way back is
["Repairing a controller"](#repairing-a-controller), and that was tried only once, on a controller that was not damaged.

All three were installed on one controller. `switch-off` and `home-led` work with the cable and over Bluetooth, and
`switch-off` over 2.4 GHz too; of `home-led` only the older version 1 was tried there. `rings` works with the
cable. Over Bluetooth and 2.4 GHz only older versions of it were tried, and the breathing described below not at all
there.

| `--with` | version | what it adds |
|---|---|---|
| `switch-off` | 1 | the time after which the controller switches itself off: 1 to 109 minutes, or never. 8BitDo's firmware: always 15 |
| `home-led` | 2 | the brightness of the Home LED, 0 to 100 % |
| `rings` | 4 | effects for the lights around the sticks: `rainbow`, `comet`, `sparks` (short flashes at random places), `battery` (a ring as full as the battery), `sticks` (each side shows where its stick is, or else its trigger or buttons) |

    8bitdo4linux firmware install controller-1.10.dat --with switch-off --with home-led             # checks, changes nothing
    8bitdo4linux firmware install controller-1.10.dat --with switch-off --with home-led --confirm   # installs it
    8bitdo4linux settings switch-off set 30                      # from then on without installing anything
    8bitdo4linux settings home-led set 40
    8bitdo4linux settings rings set comet --speed 20 --brightness 100 --color ff6000 --color2 000010   # with `rings`
    8bitdo4linux settings rings off

- You need 8BitDo's own file of controller 1.10, and the controller has to run 1.10 already. The change is made on your
  computer, and the result is always the same: one of seven known files, for each combination one. Everything under
  "Installing firmware" holds here too.
- What you do not name with `--with` is taken out. To take all out, install the same file without `--with`.
- `firmware --compare` then says "8BitDo's 1.10 with extra functions: switch-off time, Home LED". 8BitDo's software only
  sees 1.10, and replaces the functions when it installs a firmware.
- A function that is there in an older version is called "older version" and goes on working. To get the new one, install the
  same functions again; no other flag is needed, and their settings stay.
- The settings are for the controller: for all profiles, 2.4 GHz and Bluetooth. They are set over the cable or the
  dongle, not over Bluetooth. Until you set one, and after `default`, it is as with 8BitDo's firmware.
- They are not in a backup, and `reset` does not remove them. They also stay when 8BitDo's firmware is installed, which
  does not look at them, and count again when the function is installed again.
- All are in one place in the controller that can only be erased as a whole. To change one, all are read, erased,
  written again and read back. If that fails, the message says which value counts now and how to set again what is lost.
  If there is something in that place that this tool did not write, nothing is written.
- If the power goes in the middle of such a write, half a setting can stay there, and then no setting of any extra
  function can be changed. `8bitdo4linux settings extra repair` shows what is still whole, and with `--confirm` it keeps
  that and erases the rest.
- While they are saved, the switch-off time is 15 minutes for a moment. So over the dongle, a controller that was not
  used for longer than that switches off just then, and all of these settings are lost until you set them again. Press a
  button right before you change one, or use the cable, with which the controller stays on.
- `firmware recover` knows only 8BitDo's own firmware. It calls one with extra functions "not a known original", and
  replaces it.

Switch-off time: a new one counts at once, so a controller that was not used for longer than that switches off. "Never"
still ends with an empty battery, with Home, and when the link is lost. With the cable the controller stays on anyway.

Home LED: 0 is dark while the controller is connected. While it searches or pairs, the LED always has at least 1 %.

Ring light (in the app its effects are on the page Lighting, in the list of all lighting effects):

- Speed and brightness are 0 to 100, colors are RRGGBB. What you leave out stays, or is the standard of the effect if
  another one was stored. `rainbow` has its own colors.
- `sticks` needs version 2 or later of the function. The speed means nothing for it and for `battery`.
- `sparks` come by themselves, one LED or two next to each other. The first color is the flash, the second one the ring
  behind it, and the speed is how many there are: about 6 per second at 30, 11 at 100, and still one now and then at 0.
  Before version 4 each button started a wave instead, and the speed was how fast it went.
- Since version 3 the star button on the controller goes through all effects, as soon as a ring light is stored: Dynamic,
  Fire Ring, Custom, Off, Rainbow, Comet, Sparks, Battery, Sticks, and Dynamic again. The one that is stored has your
  settings, the others their standard and your brightness. What is stored does not change, and `settings rings get` says
  which effect is shown. Hold the button for a second or more for 8BitDo's next effect. With an older version the star
  button only has 8BitDo's effects.
- After 5 minutes without input the ring light breathes slowly since version 3, also with the cable, until you use the
  controller again. The older versions went dark then, but not with the cable.
- Since version 2 it sends less green in colors with more red than green, because orange looked yellowish on the
  controller. The stored color stays the one that you chose.
- For this the chip that draws the lights is set to an effect in which it draws nothing itself. It replaces the lighting
  effect of the controller until `settings rings off`, `settings led` or the star button on the controller chooses one of
  8BitDo's.
- A command counts also if you pressed the star button right before it. For that, `settings rings set` sets the effect
  each time since version 3, which is a write in the memory of that chip.
- `settings rings off` brings back the effect from before, or "Dynamic" if the daemon was restarted since then.
- An installation switches the ring light off first, and you switch it on again if the function is still there. Leave the
  star button alone until it is done: it could switch the ring light on during the transfer, and then it is only switched
  off at the end of that. While an installed firmware waits for the restart of the controller, the ring light cannot be
  switched on.
- If the function is taken out while the ring light is on, by 8BitDo's software or by `firmware recover`, the rings stay
  dark. They are not broken: `settings rings off` or the star button brings them back.
- A backup has a ring light that is on as the lighting effect "Off". Restoring any backup switches the ring light off.
- This function runs all the time. If it ever froze the controller, holding Home for about 12 seconds should switch it
  off. Try it on the cable first.

### Repairing a controller

This was tried once on a real controller: 1.09 installed from its bootloader, and then started from there without a file.
**That controller was not damaged**; a damaged one and an interruption were only simulated. 8BitDo's own software can install
the firmware too.

In the app: "Repair a Controller" in the main menu, or on the start page. It leads through the same steps, and downloads
the file itself. On the command line:

1. Unplug the cable and the dongle, and hold Home for about 12 seconds, so that the controller is really off.
2. Hold LB and RB while you plug the cable in, then let go. The controller shows up as "8BitDo Boot" (USB id 2dc8:3208).
3. `8bitdo4linux firmware recover file.dat` looks at it and changes nothing. The file is the same as for `firmware install`:
   an unmodified `.dat` file of 8BitDo for the controller.
4. The same with `--confirm` installs the file. Leave the cable in and press nothing on the controller until the result is there.

The new firmware goes into the free part of the memory first and is read back completely, and only then the controller is told to
install it. What was installed before is not touched by this command. If anything goes wrong on the way, do the same steps again.
Until then do not start the controller without LB and RB: a damaged one may look dead for hours, and only step 1 ends that.

- The battery cannot be checked in the bootloader. Charge the controller before, if you can.
- Without a file the command looks whether the installed firmware is an original of 8BitDo and whether an update is waiting.
  With `--confirm` it then starts the controller again, but only if the firmware is an original and nothing waits.
- If the command says that the controller is still in its bootloader, let go of LB and RB and run the same command again.
- If only the sticks, the triggers and the lights do not work, or if the controller still does not start with the version
  that it had, install the *other* version first and then the one that you want. Their chip is only written if the version
  changes.
- If only the lights around the sticks stay dark and the controller had the extra function `rings`, press the star button
  or use `8bitdo4linux settings rings off`.
- A dongle has the same USB id there. The command recognizes it and changes nothing in it.

## Desktop app

`8bitdo4linux-app` (GTK4 + libadwaita) is a client of the daemon socket. It lists the connected
controllers and, per controller, edits the three profiles: button mapping (click a button on the
controller picture; P1, P2, L4 and R4 can press several buttons together), sticks and triggers, vibration,
lighting, motion control and macros. It can also calibrate sticks and triggers, test vibration, and back up,
restore and reset the controller. Settings pages are edited locally and written with **Apply** (or dropped with
**Revert**); a dot in the sidebar marks unsaved changes. The bar at the bottom shows the controller's
state on the left and next to it what is not saved yet, was just saved or could not be saved. Only what
takes longer than half a second shows a thin progress line on its upper edge.

A controller opens with its profiles. Opening one makes it the active profile and shows its pages. That
needs no flash write and lasts until power-off, unless something is saved meanwhile: every save, also
the one of the Lighting page, stores the active profile with it. The list of profiles says so, and "Keep
active" there saves only that choice. "Set up" fills an empty slot with the
factory defaults. If the controller switches to another profile meanwhile, the app says so and keeps
editing the one you opened.

The lighting effect belongs to the controller, everything else to each profile. The Lighting page needs no
Apply: the controller uses each change right away, and it is saved to the controller's flash once, a few
seconds after the last one or when the app is closed. The status bar says when it is saved; a controller
switched off before that forgets the change. On the Vibration page the motors run at the sliders' levels
while you hold LT (left), RT (right) or both, also above the saved level; only Apply saves it.

The profiles under "Only on this computer" can be edited without a controller; changes to them, also of
the lighting, never reach it until you choose "Put on controller". Only the vibration test needs a
connected controller. They are stored in
`~/.local/share/8bitdo4linux/profiles` (one JSON file each, the format of `profile get --json`
with the steps of the macros added). The controller picture (front, back and top view; artwork and
generator in `crates/app/data/art`) lights the profile LEDs as the controller does (profile 2: LEDs 1 and 2).

On the Overview page and on the Buttons page of a profile on the controller, pressed buttons, triggers and sticks light up in the
picture, except Share, which the controller does not report. The picture turns to the view that has the pressed
button, or the stick that is moved at least halfway, unless a button is selected. The controller reports only the result of the active profile's
mapping: a button that acts as another lights up as that one, a disabled one not at all, and one with a macro
as what the macro presses.

A controller in D-input mode has an overview with its battery and the same live picture, there also with P1, P2, L4
and R4, and the profiles and macros on this computer. A line at the top says how to get to its settings.

The macro editor (Macros page) records a macro from the controller or builds it step by step: each
step holds buttons, triggers and stick directions for a time. Recording shows the steps as they happen
and keeps the length of every press; sticks are recorded in eight directions and triggers as pressed or
not. A profile holds four macros of up to 200 steps. The Buttons page offers them like any other function
of a button; a macro without a start button is kept (the vendor app removes it when it saves the
profile). Reading and saving macros needs the controller's switch at 2.4G, also with the cable. Do not use
a macro while it is being saved: if buttons stay pressed, press the profile button on the controller.
A macro can also repeat until its button is pressed again; the profile button stops it too, but switching the
profile in the app does not: at most it pauses the macro, which goes on when its profile is active again. After you
stop a macro with its button, the next one with a fixed number of repeats can play fewer of them, once: the
controller goes on counting where it was.
Macros can be saved as and loaded from the vendor app's `.ini` files.

Before a profile on the controller is lost, by Reset, Delete or by putting another one in its place, the app
keeps a copy on this computer, unless you switch that off in the question. With the controller's switch at BT
the copy has no macros. On the command line only `restore` keeps a copy.

Any number of macros can be kept under "Macros on this computer", as `.ini` files in
`~/.local/share/8bitdo4linux/macros`. The list is on the Macros page of every profile, and below the profiles
that are only on this computer. Without a controller, "Profiles and macros" on the start page opens both lists.
Add a macro to a profile on its Macros page, or choose it for a button on the Buttons page: Apply then copies it
into the profile, if one of the four places is free.
The copies in your profiles stay as they are when you change a macro here: add it again to use the new version.

The Firmware page shows the installed versions of the controller and of the dongle. "Compare with the original" reads the
firmware and says whether it equals the one that 8BitDo published. It cannot rule out changed firmware that hides
itself, and a second chip in the controller is not covered. "Check for a newer version" asks 8BitDo's server
(`support.8bitdo.com`) for its public list, with the release notes, and only when you press the button; nothing about
you or the controller is sent.

The page can also install firmware: "Update" if there is a newer version that the app knows, and the menu next to the
installed version for one that is the same or older. **It was not tried on a real dongle yet**, see
["Installing firmware"](#installing-firmware) for what it needs and what can go wrong. The app downloads the file from
`support.8bitdo.com`, only after you press "Install", and uses it only if it is exactly the known one. Cancelling or
closing the window keeps the old firmware until the installation begins; from then on the window stays open until the result is
there.

"Extra functions" on the same page puts changes of this project into 8BitDo's firmware 1.10. Read ["Extra
functions"](#extra-functions) first. Press "Compare" in that group, turn on what you want and press "Install". Turning
all off and installing again brings back 8BitDo's original. With an older version of a function in the controller,
"Install" puts the newer one in.

If the controller has the ring light, its effects are in the list "Lighting effect for all profiles" on the page Lighting
of every profile, between 8BitDo's own and "Off". An effect of 8BitDo's is saved as soon as you choose it, and switches
the ring light off. An effect of the ring light is not sent before you press "Switch On", or "Save" if the ring light is on
already; until then the page says that the controller does not show it yet. Its settings are next to the list while it is
chosen. Only one effect is stored: if you save another one, the page says before that this replaces your settings.

"Home LED" is on the same page. It is for all profiles too, and nothing is sent before you press "Save".

If the controller has the switch-off time, the page Maintenance shows "Switch off after": 5 to 90 minutes or never, saved as soon as you choose it. Any other
time from 1 to 109 minutes can be set on the command line; the page shows it when you open it again. Over the dongle the
app asks you to press a button first if the controller could switch off while the time is saved.

8BitDo's own page <https://web.8bitdo.com> can update on Linux too: open it in a Chromium-based browser and connect the controller with the cable. Use it for the
firmware only. We tried this once with the Ultimate 2 Wireless.

To try it without hardware or root, run the mock daemon, which keeps a profile set in memory:

```
EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --example mock_daemon
EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --bin 8bitdo4linux-app
```

## Install (Arch)

```
cd packaging/arch && makepkg -f && sudo pacman -U 8bitdo4linux-*.pkg.tar.zst
sudo udevadm control --reload
sudo systemctl enable --now 8bitdo4linux.service
upower -e | grep -i hid; upower -i <that path>
```

A build from a git checkout is a development build. It shows its commit after the version, for example
`0.1.5-dev (fc4d272)` or `0.1.5-dev (fc4d272, modified)`, and the app window has a striped header bar.
The plain version is shown by a build of an unmodified release tag, of a source archive without `.git`,
or with `EIGHTBITDO4LINUX_RELEASE=1` set (for packagers, and for screenshots). `cargo install --git`
needs the variable even with `--tag`, because cargo's checkout does not contain the tag.

## Known limitations

- The output mode (X-input, D-input or Switch) is chosen on the controller by a button held at
  power-on in 2.4 GHz mode ("Modes of the controller" above); no command changes it. The vendor
  command `05 01` is the position of the transport switch (2.4 GHz/USB or Bluetooth); the daemon uses
  it only to pick the profile bank.
- In D-input mode there are no settings, no vibration test, no calibration, no backup and no firmware version: the
  controller has no interface for them there. The daemon knows this mode by the exact start of the report
  descriptor over the dongle and leaves any other device with that id alone.
- Switch mode (dongle shows up as `057e:2009`, a Switch Pro Controller) is not supported: the
  daemon does not see the controller then, so no battery and no configuration.

## Layout

- `crates/proto`: pure protocol (framing, CRC-16/MODBUS, command builders, reply parsers), no I/O
- `crates/daemon`: the `8bitdo4linux` binary (daemon, socket, CLI, uhid, hidraw, logind)
- `crates/app`: the `8bitdo4linux-app` desktop app and a mock daemon (`examples/mock_daemon.rs`)
- `packaging/`: systemd unit, udev rule, desktop files, PKGBUILDs, nfpm (deb/rpm)

## Attribution

The uhid battery device follows [bolt-uhid](https://github.com/SuchAFuriousDeath/bolt-uhid) by
Tomáš Procházka (MIT OR Apache-2.0); see `third-party/bolt-uhid-LICENSE-MIT`. The protocol notes come
from our own reverse engineering of the Ultimate 2 Wireless.

## License

GPL-3.0-or-later.
