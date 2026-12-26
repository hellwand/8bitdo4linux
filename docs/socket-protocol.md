# Socket protocol (version 1)

The daemon listens on a Unix stream socket, `/run/8bitdo4linux/8bitdo4linux.sock`
(world-connectable file; access is decided per connection, see "Access"). Clients: the
`8bitdo4linux` CLI, the desktop app, scripts.

Framing: UTF-8 JSON, one object per line (`\n`), both directions. A connection may carry any
number of requests; responses are matched by `id`. The daemon hangs up on a request line longer than about 350 KB
(up to 0.3.0: 64 KB).

## Request

```json
{"id": 1, "args": ["status"]}
```

- `id`: client-chosen unsigned integer, echoed in the response.
- `args`: the command line as an array of strings. `args[0]` is the command; the rest are its
  arguments, exactly like the CLI (`8bitdo4linux profile get 1` is `["profile","get","1"]`).
  New commands are added as new `args` shapes; the transport does not change.

## Response

Success: `{"id":1,"ok":true,"result":<any JSON>}`
Failure: `{"id":1,"ok":false,"error":"human readable message","code":"machine_code"}`

Error codes: `access_denied`, `bad_request` (unparseable line or missing id/args), `unknown_command`, `bad_args`,
`no_device`, `device_busy`, `device_error`, `read_only_mode` (the controller is in D-input mode, see "State object"),
`update_refused` (a check before a firmware update failed), `no_function` (the firmware in the controller lacks the
extra function for this), `older_function` (it has the function in an older version, which cannot do this),
`foreign_value` (see "Settings of extra functions"), `internal`. `code` may be absent in old daemons; clients must rely
on `ok` and show `error`.

## Commands

| args | result |
|---|---|
| `["version"]` | `{"daemon":"0.1.0","protocol":1}`. `daemon` is for display: a development build reports e.g. `0.1.5-dev (fc4d272)`. Compatibility is `protocol` |
| `["status"]` | the state object (below) |
| `["refresh"]` | triggers an immediate battery sample for all devices, then returns the new state |
| `["watch"]` | `{"subscribed":true}`, then the connection also receives events (below) until closed. The current state is sent immediately as the first event. |
| `["input","watch"]`, optional `"--motion"`, optional trailing `--device <id>` | `{"subscribed":true,"device":"A1B2C3D4E5"}`, then `input` events (below) for that controller until the connection closes or `["input","unwatch"]` (`{"unsubscribed":true}`). A second `input watch` on the same connection replaces the first. `no_device` for an unknown id or no controller, `bad_args` with several controllers and no `--device`, and for `--motion` if the controller is not in D-input mode |

Device commands (details, JSON shapes and the protocol behind them: [profile-protocol.md](profile-protocol.md)).
Slots are 0-based. Complex values travel as one JSON string argument. A trailing
`--device <id>` pair selects the controller when several are connected (implied with one).

| args | result |
|---|---|
| `["profile","list"]` | gamepad mode, `cur_slot`, per slot `{slot, valid, name, macros}` |
| `["profile","active"]` | `{"slot":0,"raw":0,"led":"Dynamic"}` (no `led` from the oldest daemons); `slot` is `null` if the controller reports none (`raw` >= 3). Read from the 20-byte header (`cur_slot`), the same place the vendor app uses |
| `["profile","activate","<0\|1\|2\|none>"]`, optional trailing `"--persist"` | `{"active":1,"persisted":false,"verified":true}` (`active` is `null` for none). Sends `07 00`, a header read (the three slot flags and the bank), one `01` write of exactly offset 0x12, length 2 (`cur_slot`), then reads `0D` back (`verified` = it reports the written slot, or 6 for none). `bad_args` if the slot holds no profile (it would only apply defaults). Without `--persist` nothing is committed: the slot holds until power-off, or until something else commits. With `--persist`, after a successful read-back: `14 00 <bank> 00` with the bank from the header, then commit `06 00 23 01` (a 4 KiB flash erase/write, about 4 s; `persisted` is false if the read-back failed, nothing is committed then). Updates the state's `profiles.active` and broadcasts |
| `["profile","get","<slot>\|all"]` | `{"slot":0,"profile":{…}}`, or the whole configuration for `all` |
| `["profile","set","<slot>","<Slot JSON>"]`, `["profile","delete","<slot>"]`, `["settings","set","<slot>","<merge patch>"]` | `{"plan":"empty\|partial\|full","writes":[{"offset":152,"len":8}],"verified":true}`. `profile delete` of the active slot also switches the controller to "No profile" in the same commit (2-byte write of `cur_slot` = 3, checked with `0D` = 6): the result then has `"active":null`, `profiles.active` becomes `null` and is broadcast. `profile set` refuses macros whose steps the slot does not have ("Rules" below) |
| `["settings","set","<slot>","<merge patch>","--live"]`, or `"--no-commit"` last | as above plus `"saved":false`: the controller uses the values, its flash does not have them yet ("Settings without a commit" below). `settings set` without them also reports `saved` |
| `["settings","commit"]` | `{"saved":true}`: one flash commit of everything the controller holds, also if nothing was unsaved |
| `["settings","led","get\|dynamic\|hotwheel\|custom\|off"]` | `{"effect":"Hotwheel"}`; setting also returns `"verified"` |
| `["settings","switch-off","get"]`, `["settings","switch-off","set","<1-109>\|never"]`, `["settings","switch-off","default"]` | `{"minutes":30,"stored":true}`, see "Settings of extra functions" below |
| `["settings","home-led","get"]`, `["settings","home-led","set","<0-100>"]`, `["settings","home-led","default"]` | `{"percent":40,"stored":true}`, see the same part |
| `["settings","rings","get"]`, `["settings","rings","set","<effect>",…flags]`, `["settings","rings","off"]` | `{"on":true,"shown":"comet","stored":true,"effect":"comet",…}`, see the same part |
| `["settings","extra","repair"]`, optional `"--confirm"` | `{"damaged":true,"repaired":false,"kept":[…],"lost":[…]}`, see the same part |
| `["macro","upload","<MacroUpload JSON>"]` | `{"slot":0,"index":1,"steps":39,"verified":true}`. `device_error` if it breaks off or the steps read back differ. The macro may be incomplete then: a record with `max_steps` 0 and a `cycles_num` or `key_map` that is not 0, which plays nothing. Upload it again or delete it ("Saving a macro" in [profile-protocol.md](profile-protocol.md)) |
| `["macro","read","<slot>","<index>"]` | `{"slot","index","name","trigger","cycles","interval_ms","steps":[…]}` |
| `["macro","delete","<slot>","<index>"]` | `{"slot":0,"index":1,"verified":true}`; removes the macro from the profile. `bad_args` if there is no such macro. After a deletion that broke off, sending it again saves it |
| `["rumble","test","<left 0-255>","<right 0-255>","<ms 1-5000>"]` | `{"left":128,"right":128,"ms":500}`; motors on, wait, then an explicit stop (command `08`, no ack exists). The controller itself ends each command after about 1 s |
| `["rumble","hold","<left 0-255>","<right 0-255>"]` | `{"left":128,"right":0}`; returns at once. The motors run for 700 ms unless it is sent again (every 250 ms is fine), so they stop if the client crashes; `0 0` stops them at once, and so does any other device command, also the commit after `settings set --live`. Daemons up to 0.1.5 answer `bad_args`. The controller multiplies the strengths with the vibration levels of the active profile; with `"--full"` last they count as the highest level ("Vibration above the saved level" below) |

Every successful reply in this table but those of `settings switch-off`, `home-led`, `rings` and `extra` also carries
`"rev"`: `profiles.rev` of the state object after the command (daemons up to 0.1.5 leave it out, and it is missing until a
profile command has read the configuration). A write raises it by one, except one with `"plan":"empty"`. So a client can
tell the `state` event about its own write from others, and sees in the reply whether somebody else wrote in between (it
rose by more than its own writes). For `profile get all` it stands next to the fields of the configuration.

Calibration (stick and trigger centre/range on the controller's second chip) and reset:

| args | result |
|---|---|
| `["calibrate","start","<both\|sticks\|triggers>"]` | `{"stage":"moving","target":"both"}`. Sends `81 04 60 00 <0\|1\|2> 00 00 00 FF FF`; the ack comes only after the chip sampled 32 rest positions, so it is awaited up to 15 s, with `{"event":"progress","id":N,"stage":"centering"}` once at the start and then every second. Opens a calibration session |
| `["calibrate","save"]` | `{"saved":true,"target":"both"}`. Sends `81 04 61 00 <arg> 00 00 00 FF FF` for the session's target (the firmware answers `02 04 04 00 <status> 00`, with the status where the command byte belongs; status 05 = success); closes the session. `bad_args` without a session |
| `["calibrate","abort"]` | `{"aborted":true}` (`false` if no session was open). Ends the session in the daemon only and sends nothing: the firmware has no abort command. The controller may stay in calibration mode (sticks held neutral) until it is saved, calibrated again or power-cycled |
| `["reset","--confirm"]` | `{"slots_cleared":3,"led":"Dynamic","macros_erased":1,"motion":"off","verified":true}`, see [profile-protocol.md](profile-protocol.md). The literal `--confirm` is required (`bad_args` otherwise). Does not touch the stick calibration |

While a calibration session is open (state field `calibration`), every other device command,
including `reset` and a second `calibrate start`, is refused with `device_busy`, and battery
polling stops for that controller. A session ends on `save`, `abort`, after 120 s without a save
(logged, nothing saved, a `state` event follows) or when the controller disappears. Calibration
replaces the factory centres; no command restores them, a bad calibration is fixed by calibrating
again. A failed `start` (no ack) opens no session, but the controller may already be in calibration
mode. The same calibration can be started on the controller with LB+RB+View+Menu held for more than
7 s. `progress` events with a `stage` instead of `phase`/`done`/`total` are stage notices without a count.

### Firmware

These two commands only read. They change nothing on the controller, its unsaved settings included, and their replies have
no `rev`. Daemons up to 0.3.0 answer `unknown_command`.

| args | result |
|---|---|
| `["firmware"]` | `{"controller":{"version":"1.10","beta":false},"dongle":{"version":"1.06"}}`. `dongle` is `null` over the cable. A `version` that could not be read is `null` (`beta` is `false` then). The controller's comes from the last battery query; the other is asked for once per connection (`00 01`) |
| `["firmware","compare"]` | `{"controller":{"version":"1.10","result":"original"},"dongle":{"version":"1.06","result":"original"}}`. `dongle` is `null` over the cable. Compares checksums of the running firmware with those of 8BitDo's firmware of the same version; takes about 1 to 2 s, without `progress` events |

`result`:

- `original`: every block equals 8BitDo's firmware of that version. This is a match, not a proof: modified firmware can
  give false answers. The controller's second chip (sticks, triggers, lights) is not covered; what runs on it cannot
  be read.
- `extended`: every block equals 8BitDo's firmware of that version with extra functions of this project in it, and
  `"functions":["switch-off","home-led"]` names them ("Extra functions" below). `"older":["home-led"]` are those of them
  that are there in an older version than the one that `firmware install --with` puts in; `[]` if none is. As with
  `original` a match is no proof.
- `modified`: everything was read, and it is neither of the two. The daemon logs which blocks differ from the original.
- `unknown`: there are no values for this version (known: controller 1.09 and 1.10, dongle 1.04 and 1.06), or it is a
  beta. Nothing was read.
- `failed`: reading broke off. `version` is `null` if not even that could be read.

`device_error` if the attached device does not answer at all, `read_only_mode` in D-input mode, `device_busy` during a
calibration. Other operations are waited for. After a comparison over the dongle, a controller that is switched off
within about 20 s is seen as connected until these are over, because the dongle does not change its USB mode
meanwhile [V code]. If it is switched on again within that time, its restart does not show at all. So before the
daemon commits unsaved settings by itself then, it reads whether the controller still has them, as after a lost link.
How the data is read: [profile-protocol.md](profile-protocol.md), "Reading the firmware". [V] for controller 1.10 and dongle 1.06.

### Installing firmware

Tried on a controller (1.10 to 1.09 and back), not on a dongle yet.

| args | result |
|---|---|
| `["firmware","install","<file as hex>"]`, optional flags | the checks, or how the update ended (below) |
| `["firmware","recover"]`, then optional `"<file as hex>"`, then optional `"--confirm"` | the same for a controller in its bootloader, see "Repairing a controller" |
| `["firmware","cancel"]` | `{"cancelled":true}`. `false`: nothing is running, or it is too late |

`install` takes the content of 8BitDo's `.dat` file as hex digits. The daemon never opens a path that a client names. The file
says which device it is for. Only the unmodified files of controller 1.09 and 1.10 and dongle 1.04 and 1.06 are
accepted, by their SHA-256; a new version needs a new release of this tool. Everybody who may use the socket may do
this ("Access"). `--device` is refused with `bad_args`.

Flags:

- `--confirm`: install. Without it only the checks are made, which read.
- `--allow-same-or-older`: also if the file is not newer than the installed firmware.
- `--allow-modified`: also if the installed firmware is neither a known original nor one with extra functions.
- `--with <function>`: puts an extra function into the file: `switch-off`, `home-led` or `rings`, see "Extra functions".
  Can be repeated for others.

```json
{"state":"checked","ready":false,"target":"dongle","from":"1.06","to":"1.06","text":"not possible; nothing was changed",
 "checks":[{"check":"file","ok":true,"text":"8BitDo's original firmware 1.06 for the dongle"}]}
```

Checks, in this order: `file`, `settings` (nothing unsaved, also not of a controller that is away), `device` (exactly
one is connected: the controller with the cable, or the dongle; and nothing is in its bootloader), `controller off`
(dongle only) or `battery` (controller only: at least 50 %), `product` (the id in the running firmware), `no other
update`, `installed firmware` (is it original, or one with extra functions), `extra functions` (only if it failed),
`version`. A failed `file`, `device` or `product` ends the list; `reading` with `"ok":false` is added if the device
stops answering. `target`, `from` and `to` are `null` if they are not known. With `--confirm` a failed check is an
error, `update_refused`, with the texts of all failed ones.

Then the image goes into a second bank of the device while the old firmware runs. Blocks that are there already are
skipped, so an interrupted update goes on where it was. All of it is read back before the install command. `progress` events:
the phases `check`, `transfer` and `verify` in percent (`total` is 100), the stage `installing`, the stage `restarting`, and
the phase `compare`. **From `installing` on nothing can stop it.** Before that these keep the old firmware: `firmware cancel`
from any connection, closing the connection that sent `install`, and stopping the daemon.

`state` says how it ended, and `text` what that means and what the user should do. Only `installed` is a success:

| state | |
|---|---|
| `checked` | without `--confirm`: nothing was changed; `ready` tells whether all checks passed |
| `installed` | the device came back, and every block that runs is the one from the file |
| `installed_incomplete` | the same, but the controller's second chip (sticks, triggers, lights) does not answer |
| `cancelled`, `stopped` | nothing was installed, the firmware from before runs (a damaged one too); `stopped`: something went wrong |
| `not_installed` | the device is back with the firmware from before, and nothing is waiting in it |
| `waiting` | the update was not installed yet, the next restart does it |
| `unclear` | the new firmware is in the device, but the daemon could not find out whether it will be installed |
| `unknown` | the device did not come back within 60 s |
| `bootloader` | it stays in its bootloader (USB id 2dc8:3208); the update may still wait in it |
| `damaged` | the device runs, but with neither of the two firmwares; it may not start again, so install at once and do not switch it off |

- `update_refused` with "already waiting" follows if the device was not restarted since the install command.
- While an update or its checks run, every device command, also a second `install`, gets `device_busy`, and no battery or
  profile is read. `read_only_mode` if any controller is in D-input mode, `device_busy` during a calibration.
- If the daemon is killed after the install command and before the restart, the next restart of the device installs the
  firmware. A new daemon does not go on with an update by itself.
- The packets: [profile-protocol.md](profile-protocol.md), "Installing firmware".

### Extra functions

With `--with` the daemon puts changes of this project into 8BitDo's file and installs the result like any other. It
installs `switch-off` in version 1, `home-led` in version 2 and `rings` in version 4. What was tried on a controller:
[profile-protocol.md](profile-protocol.md), "Extra functions"; version 4 of `rings` was not tried yet. All combinations
are possible, in any order. The daemon takes only 8BitDo's own file of controller 1.10, never a finished image, and the
result has to have the known checksums of that combination. `bad_args` for an unknown function.

- The controller has to run 1.10 already, or the check `extra functions` fails, whatever the flags: its second chip
  is only written if the version changes, and that part cannot be undone if it breaks off.
- 1.10 with other functions than the installed 1.10 needs no `--allow-same-or-older`, so the file without `--with` takes
  the functions out. With the same functions it is the same version, unless one of them is there in an older version
  (`older` in `firmware compare`): then it is an update of the functions, which needs no flag either. The settings stay.
- `text` and `checks` name the functions, and which of them are older versions; `from` and `to` are only the versions.
- If the ring light is on (the lighting effects 7 to 12), whatever firmware is installed, `--confirm` sets a lighting
  effect of the controller itself before anything is transferred, as `settings rings off` does, and again before the
  install command, for the star button can have switched it on meanwhile. If that is not possible, it ends as `stopped`.
  `text` says that it was switched off. It stays off, also if the new firmware has `rings` or nothing was installed.
- If a firmware without `rings` runs at the end and the effect of the ring light is still set, `text` says why the lights
  are dark. `firmware recover` does that too: it cannot switch the ring light off before.
- `firmware recover` knows only the originals and has no `--with`.

### Settings of extra functions

`settings switch-off`, `settings home-led` and `settings rings` work if the running firmware has the function of that
name, which is checked each time by the checksums of all its blocks, as in `firmware compare` and with the same effect
on the dongle. Otherwise `no_function`. Only `settings rings off` works with every firmware.

- `settings switch-off`: `minutes` is 1 to 109, or `null` for never. `stored` is `false` if there is no value; `minutes`
  is then 15, the standard.
- `settings home-led`: `percent` is 0 to 100. `stored` is `false` if there is no value; `percent` is then 100, as with
  8BitDo's firmware. 0 is dark while the controller is connected, but at least 1 % while it searches or pairs.
- One value for the controller, for both positions of its switch. They are not in the profiles, so there is no `rev`,
  nothing is unsaved, `reset` leaves them, and backups do not have them. After each command here that can write, also a
  failed one, `extra_rev` of the state object is one higher, so a client knows when to read them again.
- `set` and `default` write only if the value is another one. All functions have their values in one flash sector, so
  before that the whole sector has to be empty or to have values from these commands and nothing else. If not, nothing
  is written (`foreign_value`, from `get` only if it is the place of this value), nor if it cannot be read
  (`device_error`).
- `settings extra repair` is the way out of `foreign_value`, for a write that was cut off by a power loss leaves such a
  thing behind, and then no value of any function can be changed. It needs any of the functions in the running
  firmware. Without `--confirm` it only reads. `kept` has the values that are whole, as arguments of `settings`
  (`"home-led set 40"`), and `lost` the functions whose place has something else; it is empty if that is next to all
  places. With `--confirm` the sector is erased, and what is in `kept` is written again and read back
  (`"repaired":true`). If `damaged` is `false`, nothing is written.
- If there is no value yet but others are, the new one is just written. Otherwise the sector is erased, read, and all
  values are written again. Then all are read back, and if one is not right, this is done once more. The reply is a
  success if all are right then. Else the `device_error` says whether the new value, the one from before or the standard
  counts now, or that it is not known, and names the commands for the values of other functions that are lost.
- A new switch-off time counts at once: over the dongle a controller that was not used for longer switches off, maybe
  before the value can be read back. Between erase and write the standard counts, whichever value is changed: over the
  dongle a controller that was not used for more than 15 minutes switches off there, and the values of all functions are
  lost until they are set again. The `device_error` says so. A button pressed right before, or the cable, prevents it.

`settings rings set <effect>`: `rainbow`, `comet`, `sparks`, `battery` or `sticks`, with the flags `--speed <0-100>`,
`--brightness <0-100>`, `--color <RRGGBB>` and `--color2 <RRGGBB>` in any order. What is left out stays as it is stored
for the same effect; if another effect was stored, or none, it is the standard of the new one. The speed means nothing
for `battery` and `sticks`; for `sparks` it is how many flashes there are, a few also with 0. Before version 4 of the
function each button starts a wave there, and the standard colors are `40c0ff` and `080008` instead of `ffe0a0` and
`080200`. `sticks` needs version 2 or later of the function: with version 1 it is refused with `older_function`, and
nothing is changed. The reply of `get` and `set`:

```json
{"on":true,"shown":"comet","stored":true,"effect":"comet","speed":20,"brightness":100,"color":"ff6000","color2":"000010","led":{"Other":7}}
```

- Only `get` also has `"effects":["rainbow","comet","sparks","battery","sticks"]`: those that the function in the
  controller can show. With version 1 `sticks` is not in it. And `"version":4`, the version of the function.
- `led` is the lighting effect of the controller, as in the state object. With `{"Other":7}` to `{"Other":12}` the
  controller draws nothing itself and the function draws: with 7 the stored effect, and since version 3 with 8 to 12
  `rainbow`, `comet`, `sparks`, `battery` and `sticks`, whatever is stored. An effect that is not the stored one has its
  standard speed and colors, and the stored brightness. Other numbers are not known, and do not mean "off".
- `shown` is the effect that the function draws now, or `null`, and `on` is `true` if it draws one. The other values are
  always the stored ones, also if the star button has chosen another effect (`shown` is not `effect` then).
- Since version 3 the star button goes through all effects as soon as a ring light is stored: `Dynamic`, `Hotwheel`,
  `Custom`, `Off`, 8, 9, 10, 11, 12, and `Dynamic` again. It has 7 in place of the number of the stored effect. It does
  not change what is stored. `led` in the state object follows with the next reading. With an older version, or with
  nothing stored, it has only the effects of 8BitDo.
- `{"on":false,"stored":false,"led":"Dynamic"}` if nothing is stored. `stored` without `on`: the star button on the
  controller or `settings led` has switched it off; `set` switches it on again.
- `set` stores the values first. Then it sets the lighting effect. Each time is a write in the controller's second chip,
  so with version 1 and 2 only if it is another one. Since version 3 always: the second chip hears of a press of the star
  button up to 3 s later, and until then only this command makes the controller forget it. A `device_error` says so if
  the values are stored but the light is not on.
- `set`, `off`, `settings led` and `reset` read the effect back. If it is another one, they read it again after a second,
  and if it still is, they set it once more. They also read again if it was the wanted one before already: the second chip
  reports the old effect while it saves a new one, which the star button can have chosen.
- `set` is refused with `device_busy` while an installed firmware waits for the restart of the controller: it may not
  have the function, and the rings would be dark then.
- `{"on":false,"stored":false,"led":{"Other":7}}`: the effect is set, but there is nothing to draw. The rings are dark or
  keep the last picture until `set` or `off`.
- `off` sets the lighting effect from before, which the daemon remembers until it ends, else `Dynamic`. If the ring
  light is not on, it writes nothing, but since version 3 it sets the same effect again, for the reason above. The values
  stay stored. The reply is `{"on":false,"led":"Dynamic"}`.
- `set` and `off` change `led` in the state object. A client that shows the lighting effect has to expect `{"Other":7}`
  to `{"Other":12}` there.

### Repairing a controller

`firmware recover` is for a controller that is in its bootloader (USB id 2dc8:3208; hold LB and RB while the cable is plugged
in). Not tried on a device yet. The file, the events, the cancel, `--device` and `device_busy` are as for `install`. The
dongle has the same USB id there and is refused after one question that changes nothing.

Checks, in this order: `file` (if there is one; it has to be for the controller), `device` (exactly one is in its bootloader,
and no other controller is connected), `product`, `no other update`, `installed firmware`. The last two are always `"ok":true`
with a file, which replaces both. A failed `file`, `device` or `product` ends the list, and so does `reading`. `from` is the
installed version if it is a known original, else `null`. `to` is `null` without a file. With `--confirm` a failed check
is `update_refused`.

- With a file: the update from before is erased, the file goes into the bank for updates and is read back, and only then the
  controller is told to install it. The running bank is never written by the daemon. After `installing` it cannot be cancelled.
- Without a file and with `--confirm`: the controller leaves the bootloader. Refused if the installed firmware is not a
  known original or an update is waiting.

The states are those of `install`, with these differences:

| state | |
|---|---|
| `left` | without a file: the controller is back with the firmware that was read before. A success, like `installed` |
| `left_incomplete` | the same, but its second chip (sticks, triggers, lights) does not answer |
| `cancelled`, `stopped` | nothing was installed, and the firmware in the controller is unchanged, which may be a damaged one |
| `unclear` | the new firmware is in the controller, but it is not known whether it will be installed. Without a file: a controller is back, but with another firmware |
| `bootloader` | it is in its bootloader again or still, mostly because LB and RB are pressed; with a file the update may wait in it, and the same command can be sent again at once |

After every end the same command can be sent again; if the controller is gone, it has to be brought into the bootloader
again first. `text` says so.

### Settings without a commit

A normal write changes the controller's working copy and then commits all of it to flash, which only
takes a limited number of erase cycles. For trying things out, `settings set` can leave the commit away:

- `--live`: the daemon commits 5 s after the last such write.
- `--no-commit`: nothing is committed for it alone; it holds until power-off. For tests and scripts.

Meanwhile `profiles.unsaved` of the state is `true`. The commit comes earlier with any other command that
commits, when the last connection subscribed with `watch` closes, and when the daemon is stopped with
SIGTERM or SIGINT (these two also for `--no-commit`). A commit without an answer is sent again after 60 s.

After a write that broke off (`device_error`) the working copy may hold half of it. The daemon then commits
nothing by itself until another write has gone through; switching the controller off brings the old content back.
Until then `profiles.unsaved` is `true` here too. `settings commit` saves what the controller holds.

To take back a write that failed, send `settings set` with the old values of every record it named, without
`--live`, and repeat that until it succeeds. It works wherever the write broke off, also if only the answer to its
commit was lost, and ends with a commit (`"saved":true`). If a `settings set` (without `--live` and `--no-commit`) or
`profile set` fails before it wrote anything, or finds no controller, the daemon no longer commits by itself what was
waiting: it may be what the client wanted to replace. It then waits for another write, as above. A `--live` write that
wrote nothing changes nothing about an earlier one, which is still committed.

- Every commit stores the whole working copy: also a profile switched with `profile activate` without
  `--persist`, which then stays active after power-off, and values somebody tried and forgot. To discard
  a value write the old one back.
- A write whose values the working copy already has commits anyway if something is unsaved
  (`"plan":"empty"`, `"saved":true`).
- If the controller is switched off first, the change is gone (the old values are back after power-on).
  The device disappears with `unsaved` still `true`, and the daemon logs it.
- If only the link is lost, or changes to the cable, the controller keeps the change. The daemon compares
  when the controller returns: `unsaved` is `true` again if the change is still there, and a `--live` one is
  committed. A daemon restarted in between does not know about it.
- A daemon that has not committed anything since it found the controller cannot know whether the flash has what the
  controller shows. `profiles.unsaved` is `false` then. The first command that saves commits also if there is nothing
  to write, so its `"saved":true` is true. A `--live` or `--no-commit` write with nothing to write answers `"saved":false`.
- The controller has separate profiles for 2.4 GHz and Bluetooth. Moving its switch restarts it with the others, and
  the change is gone: `unsaved` is `false` then and nothing is committed. Every commit goes to the store that the
  profiles were loaded from. If the controller names none, writes are refused with `device_error`.
- A patch that needs more than partial writes is committed at once (`"saved":true`).
- `settings led` is not part of this, see [profile-protocol.md](profile-protocol.md).

### Vibration above the saved level

`rumble hold … --full` runs the motors as if the active profile had both saved at the highest level, so a
higher level, or a motor saved as off, can be felt before it is saved. The daemon writes the highest levels to
the working copy without a commit, once and not for every repeat, and puts the saved ones back when the motors
stop: released, not repeated any more, or stopped by another command. A game that rumbles meanwhile is felt
at these levels too.

- They are never committed by the daemon: every other command, also the commit by itself and the end of
  the daemon, puts the saved levels back first. If that fails the command is refused with `device_error`,
  and it is tried again after 60 s. The exception: a daemon that is killed during a hold, or ends while the
  controller is away after one, no longer knows that the levels were lent. If the controller stayed on, the
  next commit stores them.
- They do not count as `unsaved` and do not raise `rev`.
- After a lost link the daemon puts them back when the controller returns. Switched off, it has forgotten them.
- The profile button of the controller commits the whole working copy. If another profile is active
  afterwards, the daemon puts the levels back and commits that. A press that ends at the same profile
  cannot be seen: the levels then stay in the flash until the next commit.

Rules for every device command:

- They run in the daemon's single device worker, one at a time; battery polling pauses while one
  runs and for 2 s afterwards, so a device operation never interleaves with a battery query.
- Every write reads the object just before, writes only what differs, reads it back and compares;
  `verified: false` means the controller accepted the writes but holds something else. `settings set`
  reads only the header and the records named in the patch, before and after, if the daemon has read
  the whole object earlier and those records are still the same; else the whole object.
- One request at a time, each waits for its ack (1 s, 4 s for commit/erase). A missing ack stops the
  operation with `device_error`; nothing is retried, the dongle may be stuck. (Exceptions: the
  LED effect and the firmware commands, which only read, ask once more. `firmware install` sends a packet up to three times,
  as twice the same does no harm there, but the restart only once.)
- The first moments after a controller links are left alone (see README). A request in that time
  waits for its end when that is at most 3 s away; otherwise it gets `device_busy` (try again
  shortly). The settle time grows only when a link drops within a minute of coming up, right after
  a query; a later drop (idle auto-off, the user) does not count.
- `macro upload` and `macro read` get `bad_args` while the controller's switch is at BT (possible with the cable):
  see "Where macros are stored" in [profile-protocol.md](profile-protocol.md).
- `bad_args` for slot/index/JSON/range violations, also for `settings set` on a slot without a profile,
  and if its `macros` name other steps than the controller has: a button must not end up on steps that are gone.
  The same goes for `profile set`: the JSON of a profile does not contain the steps of its macros. It can go back to its
  own slot while the macros there are the same, also after `profile delete`. The daemon compares the number of steps,
  the name, the repeats and the pause; another macro that has all of these in common is not noticed. For another slot set `macros.marker` to 0,
  which leaves the macros out, and add them with `macro upload`.
- Long operations send `{"event":"progress","id":N,"phase":"write","done":12,"total":40}` before the
  response (`id` is the request's; phases: `read`, `write`, `write profile`, `write macro`,
  `verify`, `read macro`). Only plans with more than 4 requests report.

## State object

```json
{
  "protocol": 1,
  "devices": [
    {
      "id": "A1B2C3D4E5",
      "model": "ultimate2",
      "name": "8BitDo Ultimate 2 Wireless",
      "mode": "xinput",
      "connection": "dongle",
      "battery_percent": 62,
      "charging": null,
      "firmware": "1.10",
      "colour": 1,
      "hidraw": "/dev/hidraw13",
      "extra_rev": 0,
      "calibration": null
    }
  ]
}
```

- `id`: stable per physical dongle/controller (USB serial); use it to address a device in later commands.
- `model`: model key of the daemon's model modules (`ultimate2`, more later).
- `mode`: `"xinput"` or `"dinput"`, as the controller was switched on; missing in daemons up to 0.2.0, which know
  X-input only. `id` is the same in both. In `"dinput"` the daemon only reads: `firmware`, `colour`, `profiles` and
  `calibration` are `null`, and every device command fails with `read_only_mode`. Settings that were not saved in
  X-input mode are neither saved nor reported meanwhile. In between the controller disappears, as it has to be switched off.
- `connection`: `"dongle"` (2.4 GHz), `"cable"`, or `"unknown"` (version 1 daemons cannot tell them apart
  without sending more than the battery query; they are the same USB device 2dc8:310b).
- `battery_percent`: smoothed 0..100, or `null` if unknown (e.g. no reply over the cable).
- `charging`: `true`/`false` if known, else `null`.
- `firmware`: controller firmware as `"major.minor"`, or `null`.
- `extra_rev`: see "Settings of extra functions"; missing in earlier daemons. It starts at 0 when a controller connects.
- `profiles`: `null` until a profile command has read the controller's configuration, then
  `{"active":0,"names":["GTA",null,null],"rev":2,"led":"Dynamic","unsaved":false,"active_saved":true}`. `unsaved` (missing
  up to daemon 0.1.5, which commits every write): the controller uses settings that are not in its flash
  yet; its change does not raise `rev`. `active_saved` (missing in earlier daemons) is `false` if the flash has another
  active slot, which is back after power-off, as after `profile activate` without `--persist`; any commit makes it
  `true`. It is `null` if the daemon does not know: for a controller that was there before the daemon, until the
  first commit, and after a commit without an answer. `active` is 0..2 or `null`; `led` is
  the LED effect as last read or written (`null` before that); `names` has one entry per
  slot, `null` for a slot without a valid profile; `rev` increases after every write operation (also
  a failed one, which may have changed something, but not a failed read), so a `state` event follows each change even when
  active slot and names stay the same. The daemon never reads the configuration on its own, with one
  exception: while at least one connection is subscribed with `watch` and `profiles` is not `null`, it
  reads the active slot and the LED effect every 3 s (the `profile active` read: `07 00`, one 20-byte
  read, `07 01`, then `41 00`;
  never during or within 3 s of another operation (`rumble hold` does not count) or during calibration; after a failed read it waits
  60 s), so `active` and `led` follow the controller's own profile and star buttons. Without watchers
  nothing is polled.
- `calibration`: `null`, or `{"target":"both","since":1766400000}` (`since` = unix seconds) while a
  calibration session is open for this controller.
- Fields may be added; clients ignore unknown fields. A breaking change raises `protocol`.

## Events (after `watch`)

`{"event":"state","state":{…state object…}}` on every change (device appears/disappears, battery
value, profile summary or other field changes). Events have no `id` (except `progress`, see
above, which also reaches connections that sent the request only; clients match it by `id` and
must not take it for the response).

## Input events (after `input watch`)

`{"event":"input","device":"A1B2C3D4E5","connected":true,"left":[0.012,-0.004],"right":[0.0,0.0],"lt":0.0,"rt":0.35,"buttons":["A","Up"],"ms":1766458800123}`

- Sticks `[x, y]` in -1..1 per axis (y positive = down, as evdev reports it), triggers 0..1, rounded
  to 0.001; normalised from the gamepad evdev node's absinfo (axes taken from its capabilities:
  ABS_X/Y/RX/RY, triggers ABS_Z/RZ or ABS_BRAKE/GAS).
- These are the values games see: the controller applies the **active** profile's dead zone and
  outer limit in firmware; no raw sensor values are available.
- `buttons`: the digital buttons held down, as games see them (after the profile's mapping): `A`,
  `B`, `X`, `Y`, `LB`, `RB`, `Select`, `Start`, `Home`, `L3`, `R3`, `Up`, `Down`, `Left`, `Right`.
  In D-input mode also `P1`, `P2`, `L4`, `R4`, each while its function is "Disabled". Clients ignore names they do not know.
- `motion` (only with `--motion`, only in D-input mode): `{"gyro":[0.1,-0.2,0.0],"accel":[0.01,1.02,0.03]}`, rotation
  around x, y, z in degrees per second and acceleration along them in g. With the controller flat on the table x points to
  the right, y up and z to the player; the rotations are right-handed (x is positive when the top edge goes up, y when the
  controller turns to the left). At rest `accel` is 1 on the axis that points up.
- `ms`: time of the change in milliseconds (kernel event time, in D-input mode when it was read); only differences are meaningful.
- The current position is sent at once, then only changes, at most every 33 ms (~30 per second); a
  pressed or released button is sent at once.
- `{"event":"input","device":"…","connected":false}` once when the gamepad node disappears
  (unplugged); samples resume by themselves when it comes back.
- In D-input mode the values come from the input reports of the hidraw node instead, in the same form.
- The daemon reads the node with its own file descriptor only while someone subscribes; it never
  grabs the device, games keep getting every event.

## Access

SO_PEERCRED of each connection is checked when it is accepted: root is allowed; any uid with an
active, local (`Remote=false`) session on a seat in logind is allowed; optionally members of a
configured group (`--group` / `EIGHTBITDO4LINUX_GROUP`, off by default). Others get one error line
(`code: access_denied`) and the connection is closed.
