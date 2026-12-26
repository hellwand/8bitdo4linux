# Profiles, settings and macros (Ultimate 2)

Pure protocol layer in `crates/proto`: `profile` (typed model), `commands` (report builders and
reply parsers), `plan` (transaction plans), `macros` (macro steps, `.ini` format, upload plan).
No I/O; the daemon sends the reports. `firmware` reads the running firmware ("Reading the firmware"). `kept` and `backup` are on top of the socket commands: profiles with the steps
of their macros, and the backup file ([backup-file.md](backup-file.md)). Source of all facts: the reverse-engineering notes
(`protocol-from-code.md`, `protocol-observed.md`). Labels: **[V]** verified in code and/or
captures, **[H]** hypothesis, **[?]** unknown.

## The configuration object

1592 bytes (0x638), little-endian, three slots in one object. Slot `s` of a record sits at
`base + s * size`. Nothing in a packet header selects a slot; the host always reads or writes ranges
of the whole object. `profile::Config` keeps the raw image, so bytes without a known meaning
(padding, unused fields) survive parse/serialize unchanged; `Config::to_bytes` equals the input for
all five captured device images.

| offset | size | field | encoding |
|---|---|---|---|
| 0 + 4s | 4 | slot marker `flag[s]` | `0x20200911` valid, `0` deleted, `0xFFFFFFFF` never written |
| 12 | 4 | `crc_value` | app-side CRC, **not checked by the firmware** [H strong]; ignored by plans |
| 16 | 2 | `gamepad_mode` | profile bank: 1 Bluetooth, 3 2.4 GHz/USB. The firmware writes it when it loads the working copy, so it tells which store that came from [V] |
| 18 | 2 | `cur_slot` | firmware-owned (3 = none [H]); ignored by plans |
| 20 + 32s | 32 | name | UTF-16BE, max 16 chars, zero padded (0xFF = blank) |
| 116 + 12s | 12 | rumble | marker, float L, float R = UI level / 5 |
| 152 + 8s | 8 | sticks | marker, L start/end, R start/end; 0..128 = 0..100 % |
| 176 + 8s | 8 | triggers | marker, LT start/end, RT start/end; 0..255 |
| 200 + 8s | 8 | special | marker, feature bits (below) |
| 224 + 92s | 92 | button map | marker, 22 x u32 output mask, order A B X Y LB RB LT RT L3 R3 Select Start Share Home Up Down Left Right P1 P2 P3 P4 |
| 500 + 216s | 216 | macro bindings | marker, `total_cnt` (the firmware looks at this many records, so it reaches the last used one [V code]), 3 pad, 4 x 52-byte record (name, mode, max_steps, offset j*4096, key, cycles, interval) |
| 1148 + 8s | 8 | X-input vibration range | marker, L start/end, R start/end (%, default 1/100) [H use] |
| 1172 + 12s | 12 | motion | marker = on/off, button mask, method (0 none, 1 hold, 2 toggle), sensitivity 1..10, dead zone 0..100, target (0 off, 1 right, 2 left stick) |
| 1208 + 12s | 12 | LED dynamic | marker, colour, background |
| 1244 + 16s | 16 | LED hotwheel | marker, colour, background, speed 1..15 [H range] |
| 1292 + 100s | 100 | LED custom | marker, 24 colours [H: 12 per ring] |

Colours are `0x00RRGGBB` stored little-endian, wire bytes `BB GG RR 00` (`ff 00 00 00` is blue). [V]
Feature bits (`profile::feature`): 0x1 invert LX, 0x8 invert RY, 0x80 swap triggers [V captured];
0x2 invert LY, 0x4 invert RX [H]; 0x10 swap sticks [V code]; 0x100 swap left stick and
D-pad [V]; 0x200..0x4000 and 0x10000+ [H]/[?]; 0x8000 vibration, never looked at by firmware 1.10 [V code].
Output masks: see `profile::Output` (Turbo 0x800000/0x1000000, stick directions,
Swap 0x8000000 are known values). Unknown masks and bits are preserved
(`Output::Other`).

With 0x100 the left stick only presses D-pad directions, and the D-pad moves the left stick fully [V]. The stick
does so from about half way; the functions and macros of the four D-pad buttons do nothing meanwhile. Another button
mapped to a D-pad direction still presses it [V code, firmware 1.10; not tried by us].
The vendor app switches 0x10, 0x1 and 0x2 off with it, and it off with those. The triggers have no vibration of their
own: rumble drives two motors only, and the X-input vibration range has no effect either [V code].

A button map entry can have several output bits: the button then presses all of them. Tried on P1, P2, L4 and R4 over
the dongle, on L4 with the cable too [V]; it holds for all 22 inputs [V code, firmware 1.10]. In the JSON it is the
number, `{"Other": 12288}` for A + B (0x3000);
`Output::parts` splits it for display.

- Any combination of the bits 0x1..0x8000 and Home (0x20000) works [V code]; A with B, LT or Home, and Up with
  Right were tried [V]. LT and RT are then always pressed fully (LT [V], RT [V code]). A D-pad with opposite
  directions depends on the output mode [V code].
- P1..P4 as outputs are seen only in D-input and over Bluetooth [V code]. In D-input a paddle shows as itself only
  while its mapping is Disabled [V].
- The physical Share button sends no input event, in X-input and in D-input [V].
- Share (0x10000, tried with A [V]), Turbo auto (0x1000000), Swap (0x8000000, so also the right stick directions) and
  left stick right (0x10000000) make the whole button silent, also in a combination [V code].
- 0x40000, 0x80000, 0x100000, 0x400000, 0x800000 and 0x20000000 are in no report: no effect [V code].

Mappings, combinations and macros of the active profile act in D-input mode too [V].

## Commands (channel 4 unless noted, all built in `commands`)

| function | wire | reply |
|---|---|---|
| `enter_config` / `leave_config` | `07 00 <0/1>` | ack `07`; wraps every config transaction [V call, H effect] |
| `select_platform_bank(mode)` | `14 00 <mode>` | echo; sets which store the next `06` writes, nothing else ("Two profile stores") [V code] |
| `read_object` | 36 x `02 00`, len 45, total 0x638 | data at `[18..]`, `ObjectReader` reassembles |
| `read_header` | `02 00`, len 20, total 20 | `cur_slot` in the first two data bytes |
| `write_range` / `write_object` | `01 00`, len <= 45, total 0x638, offset | ack, `[6..7]` = bytes accepted |
| `commit(bank)` | `14 00 <bank>`, then `06 00 23 01` | ack `06`; slow (flash), 4 s timeout [H] |
| `led_effect_set` / `led_effect_get` | `40 00 <n>` / `41 00` | effect in data byte 18: 2 dynamic, 3 hotwheel, 4 custom, 6 off. 5 is off too on a normal controller, but a Dynamic theme of the Wuchang edition [V code]; the star button and we write 6 [V], the vendor app 5 there. 7 to 12: the ring light, see "Their settings". Over the cable about one in ten `41 00` gets no answer, the next one always does [V] |
| `device_info` | `00 01` | firmware, beta, PID (0x6012 cable, 0x6013 dongle) of the attached device [V] |
| `input_mode` | `05 01` | byte 18 = transport switch position: 1 = 2.4 GHz/USB, 0 = Bluetooth. Not the output mode (X-input/D-input/Switch), which is picked by a button held at power-on (hold B, press Home = D-input; Home alone = X-input [V]) and cannot be read or set by a command; it shows as the dongle's USB id (310b X-input, 6012 D-input, 057e:2009 Switch). Decides the profile bank at the next restart; not used for commits, see "Two profile stores". [V read, V meaning] |
| `attached_pid` | ch5 `08` | PID in `[18..19]` [V] |
| `colour_version` | ch5 `00 21 01` | `02 22 <fw> .. <colour at [6]>` [V] |
| `linked` | `20 01` | byte 18 == 1 linked, byte 6 is always 1 [V]; only the dongle answers |
| `status` | `21 01` | see `ultimate2::parse_status` |
| `macro_erase` | `04 01`, arg `(mode<<8)\|slot`, u32 4096 at `[6..9]`, offset j*4096 | ack [V], after about 4 s [V code]; the three macro commands are only built for bank 3, slot 0..2, index 0..3 ("Where macros are stored") |
| `macro_write` | `03 01`, 32-byte chunks, CRC, total = padded len + j*4096 | ack [V]; writes to flash at once, no `commit` needed [V code] |
| `macro_read` | `02 01`, 32-byte chunks | data [V] |

Every builder returns `Request { report: [u8; 64], ack: Ack, timeout_ms }`. The caller sends one
report, reads until `ack.matches(reply)` or the timeout, then sends the next. Send each write once;
the app's 2-3 resends are a DLL retry loop the device does not need. Bytes behind the payload are
zero (the app sends uninitialised 0xCC). Read-request CRCs are computed over the zeros we send.

## Reading the firmware (`firmware`)

For `firmware compare`. The commands for updates are on channel 5 (the attached device) and 6 (the controller behind
the dongle). They can also erase and write ("Installing firmware"), so this module has builders for two commands only, which read, and only
for the running image; the address is checked in the builder. All of it was tried on a
controller 1.10, with the cable and over the dongle, and on a dongle 1.06: every block was equal [V].

| function | wire | reply (`02 05 <status u16> <cmd> 00`, then bytes 6..17 of the request; data from byte 18) |
|---|---|---|
| `read` | `<5\|6> 05`, len <= 46, offset = flash address | the bytes [V code] |
| `checksum` | `<5\|6> c3`, len 12, data: u32 offset, u32 length, 4 x 0 | u16 CRC-16/MODBUS, u32 byte sum of that range [V] |

- The offset of `c3` counts from the bank for updates (controller 0x32000, dongle 0x13000), with a wrap at 32 bits and
  no check. The running image is at 0x5000, so its offsets are 0xFFFD3000 and 0xFFFF2000 [V]. The offset of `05`
  is the address itself.
- `c3` counts in steps of 0x80 and looks at 15 bits of the length only: the builder allows multiples of 0x80 up to
  0x7F80 [V code].
- Allowed addresses: controller 0x5000-0x28FFF, dongle 0x5000-0xEDFF (the end of its image). The controller's image ends
  at 0x287FF; the rest of that block is 0xFF in the original, and modified firmware is said to use it [H].
- The tables have CRC and byte sum per 0x1000 bytes for controller 1.09 and 1.10 and dongle 1.04 and 1.06, computed from
  8BitDo's files. 1.09 and 1.10 differ in 33 of 36 blocks, the two dongle versions in all 10.
- Version and product id come from `00 01` (attached device) and `21 01` (controller behind the dongle). Before the
  blocks, the product id in the image itself is read (address 0x501C), so that no device is compared with the values of
  the other.
- A reply repeats length, CRC and offset of its request. All of it is compared, so a late reply does not count for the
  next block. A request without an answer is sent once more; then the comparison ends as `failed`.
- On channel 6 `c3` makes the dongle keep its USB mode until about 20 s after the last packet [V code]. We use it there
  all the same: 37 requests take about 1.2 s (32 ms each; 19 ms with the cable). `05` does not have that effect, but would need
  3206 requests, about 30 s at 9 ms each.

## Installing firmware (`update`)

For `firmware install`. Tried on a controller with the cable (1.10 to 1.09 and back) [V], not on a dongle yet. The commands are those of the vendor's app, captured while it updated a
dongle and, over the dongle, a controller [V]. We use channel 5 only: the dongle, or the controller on the cable (there
[V code]).

| function | wire (`81 05 <cmd>`, len at 6, CRC at 8, total at 10, offset at 14, data from 18) | |
|---|---|---|
| `unlock` | `c1` | lifts the write protection, as every saved profile does |
| `UpdateBlock::checksum` | `c3`, data: u32 offset, u32 length, 4 x 0 | as in "Reading the firmware", here without the wrap |
| `UpdateBlock::erase` | `04`, offset | erases one block of 0x1000 bytes |
| `UpdateBlock::writes` | `03`, len = total <= 46, offset, data | writes; status 1 if the CRC is wrong |
| `UpdateFile::install` | `c4`, len = total = 8, data: u32 size, u32 version | writes the record "install this" |
| `restart` | `07`, len = total = 8 | answers, then restarts |
| `Record::read` | `05` | the record, 0x34 bytes at 0x31000 (dongle 0x12000): version at 0x0C, 0xAEB14D6C at 0x18 if an update is waiting, bank at 0x1C, size at 0x20, CRC-16 of the first 0x30 bytes at 0x30 [V code] |

- Offsets count from the bank for updates, 0x32000 (dongle 0x13000), and are the same as in the image. The firmware
  running at 0x5000 cannot be reached. Behind the bank are macros, pairings and profiles, on the dongle the factory
  calibration, and the firmware does not protect them [V code]. So no function takes an address: the packets come out of the
  block loop over the file, and `in_bank` makes none that leaves a block or the image.
- The firmware does not check product, version, size or image, and answers status 0 also for writes that it leaves
  out [V code]. Only the checksums that are read back count.
- The file: 28 bytes (version, 0x5000, size, product id, 3 words that are not used), then the image. Checked are the
  SHA-256, all of these fields, `KNLT`, product id and version in the image, its CRC-32 and byte sum, and the byte sum of the
  second chip's image.
- From `c4` on any restart may install the image, so there is no cancel any more. `07` is only sent when the record was
  read back and is right.
- What the bootloader does then: it takes the record only with the mark, the right CRC and a size of 1 to 0x3EFFF,
  copies the bank, clears the record, and flashes the controller's second chip if its version differs [V code]. It stays
  in the bootloader (USB id 2dc8:3208 for both devices) if no image is right, the controller also with LB and RB pressed
  at the start.
- The tests use made-up images. With `EIGHTBITDO4LINUX_FIRMWARE_DIR` set to a directory with 8BitDo's four `.dat` files they
  also check and install those, on the simulated device; without it these tests say "skipped" and pass.
- There are no functions for the commands of the running firmware that enter the bootloader or write to an absolute address.

## Extra functions (`update::modules`)

For `firmware install --with`. `build` puts in `switch-off` in version 1, `home-led` in version 2 and `rings` in version 4.
All three were installed on one controller. `switch-off` and `home-led` work with the cable and over Bluetooth [V],
`switch-off` over 2.4 GHz too [V]; of `home-led` only version 1 was tried there. Version 4 of `rings` was not tried on a
controller yet, only in emulators. Version 1 works with the cable and over 2.4 GHz, version 2 with the cable and over
Bluetooth, version 3 with the cable: the star button through all effects, and the breathing with rainbow and comet [V].
The breathing over Bluetooth and 2.4 GHz was not tried. A function is a `Module`: the places in the running image of
controller 1.10 that it changes, and its entry in the directory. `build` is one function without I/O: 8BitDo's file,
known by its SHA-256, and a set of modules give a new file, always the same, whose SHA-256 has to be the known one of
that set. `UpdateFile::parse_with` makes the packets of it and compares its checksums with the known ones.

| address | bytes | |
|---|---|---|
| 0xB000 | 12, and 4 for each module | the directory: `8B4L-FW`, 0, layout 1, number of entries, 0, 0; then number, version and u16 address of each module |
| 0xB040 | 80 | `switch-off`: its code and constants |
| 0xF3D0 | 4 | `switch-off`: the call, in place of loading the counter and the limit 8999 |
| 0xB100 | 256 | `home-led`: its code and constants |
| 0xF736, 0xFBAC | 4 each | `home-led`: the calls, every 200 ms and before the controller switches off |
| 0xC000 | 1268 | `rings`: its code and constants |
| 0xCC00 | 468 | `rings`: its code for the star button |
| 0xD986, 0xFD92 | 4 each | `rings`: the calls, in the main loop and before each message to the second chip |
| 0xD99C, 0x11C7C | 4 each | `rings`: the calls for the star button, before the message with the buttons and when `40` sets an effect |
| 0x1CA60 | 8 | CRC-32 and byte sum of the image |

- The places at 0xB000, 0xB100, 0xC000 and 0xCC00 are empty in the original. The numbers of the modules are 1, 2 and 8.
  Version, headers and the second chip's image stay the same.
- The directory is no proof. `firmware::builds` has the checksums of all blocks for the original and for every set of
  modules, and `firmware::recognise` compares all of them. It also knows the older sets: the four with version 3 of
  `rings` (1236 bytes at 0xC000), the four with version 2 of it (1044 bytes there, without the code and the calls for the
  star button) and the six with version 1 of `home-led` or `rings` (224 and 796 bytes in the same places). Records of an
  older version are valid in the later ones.
- `home-led`, version 2: if the record reads as erased, the last brightness stays for 2 s, so that the LED does not
  flash while a setting is saved. This needs a chip register that gives back what was written into it, which only the
  controller can show; if it does not, the LED flashes as with version 1.
- `rings`, version 2: the effect `sticks`; the comet changes the ring on the side where they are next to each other; and
  less green in colors with more red than green. The record keeps the color that was chosen.
- `rings`, version 3: the star button goes through all effects, see below, and after 5 minutes without input the lights
  breathe, down to a sixteenth, also with the cable. Any input ends that. Version 1 and 2 were dark then, but not with
  the cable.
- `rings`, version 4: `sparks` are flashes that come by themselves, where each button started a wave before, and have other
  standard colors (`Rings::standard_in`). A trigger that rests slightly pulled after a short click does not count as
  input any more, for the game gets 0 for it too; it kept the lights from breathing.

### Their settings (`extra`, `switch_off`, `home_led`, `rings`)

They are in the flash sector 0x78000, which 8BitDo's firmware does not use [V code]; it was empty on a controller [V].
Each module has 32 bytes at 0x20 * (number - 1): a record, then 0xFF. The rest of the sector is 0xFF. Without a valid
record a module does what the original does.

| offset | size | `switch-off`, at 0x78000 |
|---|---|---|
| 0 | 4 | `OFF1` |
| 4 | 2 | limit: minutes * 600 - 1, or 0xFFFF for never. The controller counts one step without a button every 100 ms while it is linked, and switches off above it; a limit below 599 is not valid |
| 6 | 2 | the limit with all bits inverted |

| offset | size | `home-led`, at 0x78020 |
|---|---|---|
| 0 | 4 | `HOME` |
| 4 | 2 | brightness: percent * 20. 0 is dark while linked or on the cable; while searching or pairing it is at least 1 % |
| 6 | 2 | the brightness with all bits inverted |

| offset | size | `rings`, at 0x780E0 |
|---|---|---|
| 0 | 4 | `RNG1` |
| 4 | 1 | effect: 1 rainbow, 2 comet, 3 sparks, 4 battery, 5 sticks (since version 2; version 1 sends nothing then) |
| 5 | 1 | speed, 0 to 255. Means nothing for 4 and 5. For 3 it is how many flashes there are (since version 4): about 0.8 per second at 0, 5.9 at 30 %, 11 at 100 % |
| 6 | 1 | brightness, 0 to 255 |
| 7 | 1 | 0 |
| 8 | 3 | first color: G, R, B |
| 11 | 3 | second color: G, R, B |
| 14 | 2 | the sum of the bytes 4 to 13, with all bits inverted |

| function | wire | |
|---|---|---|
| `read` | `<5\|6> 05`, len 32, offset 0x78000 + place | channel 6 behind the dongle: on 5 the dongle would answer from its own flash |
| `checksum` | `<5\|6> c3`, offset 0x46000, length 0x1000 | the whole sector; empty: CRC 0xBFFE, sum 0xFF000 [V, cable] |
| `erase` | `04 01`, arg 0x0306, len 4096 | bank 3, slot 6 of the macro commands is 0x78000. It takes the records of all modules |
| `write` | `03 01`, arg 0x0306, len = total = 32, CRC, offset = place, data | one record and 0xFF |

The packets are constants, and only the place (one of three) and the record are filled in: slot 5 would be the pairings
and slot 7 the controller's own address, and the firmware checks nothing. The builders for macros still refuse slot 6.

`rings` draws only while the second chip has the lighting effect 7 (`40 00 07`, read with `41`), in which that chip
draws nothing itself [V], or since version 3 also one of 8 to 12.

| effect | |
|---|---|
| 7 | what the record says |
| 8 to 12 | rainbow, comet, sparks, battery, sticks. If the record is for another one: standard speed and colors, and the brightness of the record |

Since version 3 a short press of the star button leads from 2 over 3, 4 and 6 to 8 to 12 and back to 2, if there is a
valid record. In place of the number of the effect that is in the record it has 7. Held for a second or more it does what
8BitDo's firmware does: the next one of 8BitDo's effects, or the first after ours. It never writes the record. `41` can still
have the effect from before for up to 3 s after a press, and only a `40` makes the controller forget a press that the
second chip has not heard of yet.

The second chip keeps the effect over power-off, and each `40` writes a page of its flash, also with the same value. So
with version 1 and 2 it is sent only if `41` says another one, and since version 3 once for each command of the user. There
the star button leads from 7 to 2.

## Repairing a controller from its bootloader

For `firmware recover`, module `update::boot`. **Not tried on a device yet**, but for `product`, `leave` and the reading, which a
controller answered [V]. The rest is from the code of the controller's bootloader [V code]. The dongle has the same
USB id, 2dc8:3208, and other addresses, so `product` is asked first.

HID with 64 bytes and **no report id** (hidraw wants a 0 in front). The layout is the one of `81 05`, one byte earlier. The reply is
`00 05 <status u16> <cmd u16>`, then length, CRC, total and address of the request from byte 6 on, and the data from byte 18.

| function | wire (`05 <cmd>`, len at 5, CRC at 7, total at 9, address at 13, data from 17) | |
|---|---|---|
| `product` | `08` | 0x6012 for the controller, 0x6013 for the dongle; len = total = 2 in the reply |
| `read_record`, `read_running`, `Part::reads` | `05`, len <= 46, address | reads flash |
| `Part::erase` | `04`, total = 0x1000, address | erases one sector: `total` is the number of bytes. len = total = 0 in the reply |
| `Part::writes` | `03`, len <= 46, address, data | writes; status 1 if the CRC is wrong |
| `leave` | `07` | restarts at once. The write often ends with EPROTO and without a reply [V] |

- Addresses are absolute, and the bootloader protects only itself. So `change` is the only maker of packets that erase or write,
  and it makes them only for the record (0x31000) and for the image in the bank for updates (0x32000 to 0x557FF). It also answers
  status 0 to what it leaves out, so everything is read back.
- The order: erase the record and read it back, or a waiting update could be installed over the repair. Erase the first
  block of the bank, write the bank from its last block to the first, read all of it. Write the record that `c4` would write, read it back. `leave`. The
  bootloader then does the same as after a normal update, and repeats its copy after a power loss.
- Without a record a power loss is not repaired by itself. If the first sector of the running bank is empty, the bootloader reads for
  hours and does not show up on USB. If the running image is damaged and the image in the other bank is right, it starts the
  damaged one. LB and RB at the start come before all of that. While the bank is filled its first block is missing,
  so it is not right.
- The second chip is written at the next start, and only if its version differs.
- Not used: `02`, and the special addresses for the version and the serial number.

## Transaction plans (`plan`)

- `read_plan(bank)`: `07 00`, optional `14`, 36 reads, `07 01`.
- `write_plan(old, new)`: compares the two serialised images and emits what the app would send:
  `07 00`, one `01` chunk run per changed record, `14 <bank>`, `06 23 01`, `07 01` (the `14` is ours). Partial-write units: slot
  flag + name + crc (rename, three writes), rumble, sticks, triggers, special, single mapping entry,
  macro record (or only a macro name), motion, dynamic, hotwheel, custom LED. Anything else that
  differs (gamepad_mode, X-input vibration range, record markers, ...) or 36+ packets: full write
  (`07 00`, 36 x `01`, `14 <bank>`, `06 23 01`, `07 01`, rewrites all three slots). Nothing differs: empty plan.
  `crc_value` and `cur_slot` differences are ignored.
- Always diff against the object just read from the device, not against a cached copy.
- `macros::upload_plan`: the parts of a macro upload, see "Saving a macro".

## Where macros are stored

From the code of firmware 1.10 [V code], bank 1 not tried on a controller. The macro commands name a bank, a slot
and an offset. The address is `(slot + 0x18) * 0x4000 + offset` for bank 3 (2.4 GHz), `(slot + 0x1B) * 0x4000 +
offset` for bank 1 (Bluetooth) and always 0x60000 for any other. Nothing is checked.

- In bank 1, slot 2 starts at 0x74000. The Bluetooth pairings are at 0x74000 and 0x75000, and data for the
  radio at 0x77000. The controller uses bank 1 when its switch is at BT, also with the cable plugged in.
- The builders therefore refuse every bank but 3, and slots, indexes and step counts out of range
  (`MacroError`). In bank 1 macros cannot be read or saved, only removed from a profile.
- Removing a macro leaves its steps in flash: nothing starts them, every upload erases first, and a macro
  that is just playing goes on from there.

### How often a macro plays

From the code of firmware 1.10 and, where marked [V], seen on a controller:

- `cycles` 1..255 is the number of rounds [V for 3]. The firmware counts in one byte, so 0 and everything from 256 on
  repeats without end (`profile::is_endless`) [V code]. The vendor app writes 0xFFFFFFFF for that, which does so [V].
  We keep the number that is there.
- The button of the macro, pressed again, stops it at once and releases its buttons [V]. With `cycles` 1 it does not:
  that macro always runs to its end [V code]. The profile button on the controller stops a macro for good [V].
- While one macro plays, the buttons of the others do nothing [V].
- `profile activate` from the PC does not stop a macro that repeats without end. With a profile without macros it
  pauses, and it goes on when its own profile is active again [V]. The rule: while the active profile has no macro
  table (`marker` not enabled, as in a deleted one), the macro stands still, and it goes on when a profile with one
  is active; a write does not stop it either [V code].
- `interval` is the pause in ms after every round [V], with nothing pressed by the macro. 0 leaves about 1 ms [V code].
- After a stop by the button the round counter is not cleared: the next macro with 2..255 rounds can play fewer, once.
  After a stop in round 20 a macro with 3 rounds played one, and then three again [V].
- Without a link the macro goes on until the controller switches itself off; it does not start again after that
  [V code].

### Saving a macro

A record plays whatever is in its block. An erased step is every button for 65 s [V code], so no record with a
button may ever point at steps that are not complete. A write to the working copy counts at once, and the
profile button can commit it at any time. The daemon therefore does this:

1. Write the record hidden: no button, 0 steps, but with its name, cycles and interval. Commit, also if the
   working copy has it already, and read it back.
2. Erase the block, write the steps, read them back and compare. The controller acknowledges steps it did not write too.
3. Write the finished record, commit, read it back.

If this breaks off, a restart finds the old macro complete, the hidden record or the new macro. The hidden one is
shown as incomplete (`MacroBindings::incomplete`); its button does its normal job. The steps are gone and
have to be written again. The name in the hidden record is ours, the vendor app has no such state.

If the link is lost during such a write and the controller stays on, its working copy has half of it, which the
next save of anything commits. The records of the first macro go out in two packets, the steps before the button:

- Hidden by half: 0 steps, but still a button, which then does nothing. It counts as incomplete too.
- Finished by half: all steps, which were read back before, but no button. It is a macro without a button.

Two gaps remain [V code]:

- A macro that is playing while its block is erased goes on with the erased steps until the new ones are there.
  If the upload breaks off just then, buttons stay pressed; the profile button on the controller ends that.
- There is no second copy of a profile store. A power cut during a commit can cost its profiles.

## Working copy and flash

What the firmware (controller 1.10) does with a write, from its code [V code]. Seen on a controller: the
rings follow an uncommitted write at once, and it is gone after a power cycle.

- `01` copies the data into the working copy in RAM and at once sends the active profile's settings to
  the second chip, which drives the lights. They include the dynamic, hotwheel and custom LED records.
  That chip draws every frame from the copy it got. The flash is read only at power-on (and after the
  erase of all profiles).
- `06 00 23 01` writes the working copy to flash and does nothing else: the lights do not depend on it.
- So a record written without a commit is used at once if its profile is active, reads back as written,
  and is gone after power-off. The profile button on the controller commits the whole working copy too
  (2.4 GHz and cable).
- `40 00 <n>` (LED effect) is separate: the second chip erases and writes a flash page of its own each
  time, also for the effect it already has. No command only shows an effect, so it is sent only when the effect
  changes. The star button saves its changes the same way.

### Two profile stores

From the code of firmware 1.10 [V code]. Tried with the cable: with the switch at BT the controller shows other
profiles than at 2.4G, and a profile saved there with `14 1` was still there after moving the switch to 2.4G and back,
while the ones for 2.4 GHz stayed as they were. [V] A commit without `14` was not tried.

- There is one working copy and two stores in flash: 0x7A000 for 2.4 GHz (bank 3) and 0x7B000 for Bluetooth
  (bank 1). The switch on the controller decides which one is loaded, not the cable: with the cable plugged in and the
  switch at BT, everything here works on the Bluetooth profiles.
- `06` writes the whole working copy to the store chosen by the last `14`. After every restart that is the one for
  2.4 GHz. So a commit without `14` can put the Bluetooth profiles over the others.
- `commands::commit` therefore always sends `14 <bank>` right before `06`, with `gamepad_mode` from the header just read.
  Any other value than 1 or 3 is refused (`UnknownBank`). `05 01` is not used for it: it shows the new
  position of the switch about 1 s before the controller restarts with the other store.
- That restart drops everything that was not committed.
- The profile button commits to the store of the switch, whatever `14` says. In a live Bluetooth connection it
  does so at power-off. A profile activated by the host is not saved that way.

## Proposed socket commands

Implemented in the daemon (summary in `docs/socket-protocol.md`, which also lists `profile active`
and `rumble test`). Device selection: an optional trailing `--device <id>` args pair is omitted here;
with one device it is implied. Slots are 0-based in the API (the app shows
"slot 1" for 0). Complex values travel as one JSON string argument. JSON of the types is the
`serde` form of the proto types (`Slot`, `MacroUpload`): names are strings, `Output`/`Button`/
`MotionTarget`/... are variant names (`"A"`, `"RightStick"`, unknown values and combinations of outputs
`{"Other": 123}`),
markers and colours are plain numbers.

| args | result |
|---|---|
| `["profile","list"]` | `{"gamepad_mode":"Windows","cur_slot":0,"slots":[{"slot":0,"valid":true,"name":"GTA","macros":1},{"slot":1,"valid":false,"name":null,"macros":0},...]}` |
| `["profile","activate","<0\|1\|2\|none>"[,"--persist"]]` | `{"active":1,"persisted":false,"verified":true}`; firmware analysis: one `01` write of offset 0x12 / length 2 (`proto::commands::set_active_slot`, the only write builder without caller-supplied offset: the firmware does not bounds-check `01`), CRC `01 B0` / `00 20` / `00 D0` (slots 0..2), `01 40` (none = 3); read back with `0D` (reply byte 18: 0/1/2 = that slot, 6 = no valid slot active, which is also what "none" reads as; verified live 2026-12-22). Refused for a slot without profile. Persisting needs the commit (`14` with the bank from the header, then `06`), i.e. a whole-object flash write: only on `--persist` |
| `["profile","get","<slot>"]` | `{"slot":0,"profile":{<Slot JSON>}}` (also `["profile","get","all"]` for the whole `Config`) |
| `["profile","set","<slot>","<Slot JSON>"]` | `{"plan":"partial","writes":[{"offset":228,"len":4}],"verified":true}`; daemon: read, rebase (`Config::rebased_on`), `write_plan`, execute, re-read and compare. Refused if a macro record names steps that the slot does not have |
| `["profile","delete","<slot>"]` | same shape; clears the slot markers like the app (`clearConfigWith`). If the slot is the active one (`cur_slot` from the object just read), the one safe 2-byte `cur_slot` = 3 write (`set_active_slot(None)`) goes in before the plan's commit, so a single flash commit persists both; `0D` must then read 6, and the result gains `"active":null`. Otherwise `cur_slot` is left alone |
| `["settings","set","<slot>","<merge patch>"]` | RFC 7386 merge patch applied to the slot, e.g. `{"sticks":{"left_start":38},"special":{"features":9}}`; result as `profile set` |
| `["settings","led","get"]` / `["settings","led","<dynamic\|hotwheel\|custom\|off>"]` | `{"effect":"Hotwheel"}` |
| `["macro","upload","<MacroUpload JSON>"]` | `{"slot":0,"index":1,"steps":39,"verified":true}`; JSON `{"slot":0,"index":1,"name":"jump","trigger":"P1","file":{"cycles":1,"interval_ms":0,"steps":[{"ms":469,"keys":0,"trigger":0,"left_joy":32639,"right_joy":65407},...]}}`; an `.ini` file can be converted client-side with `MacroFile::parse_ini` |
| `["macro","read","<slot>","<index>"]` | `{"steps":[...]}` |

Long operations (full write, macro erase) send `progress` events as in the socket protocol.
Implementation notes (deviations from the first draft, all additive): `profile delete` sets the markers
of slot, rumble, sticks, triggers, special, button map, macros and X-input vibration range to 0 and leaves
motion and LED as the app does; `led set` also returns `verified`; `macro read` returns name, trigger,
cycles and interval besides `steps`; reads send no `14` (they ignore it); `macro upload`: see "Saving a macro"; `rumble test` sends `81 04 08` with left in byte 6 and right in byte 7 (the controller multiplies both with the active profile's rumble record [H from firmware analysis]), waits
`ms`, then sends `0 0`. The firmware runs the motors for a fixed time of its own (100 ticks of 10 ms,
about 1 s), so a longer `ms` only waits. [H] `rumble hold` repeats the command instead.
Errors: `bad_args` for index/name/step-count violations, `device_error` for missing acks (timeout)
or a read-back that differs from what was written.

## Reset (`["reset","--confirm"]`)

Built only from the writes above, no factory command of the firmware (`81 05 00 61 01`, `66 AA 64`,
`81 05 00 51 00` have no builder). Steps: read the object; clear all three slots like `profile delete`
(markers of slot, rumble, sticks, triggers, special, map, macro bindings and X-input range set to 0,
names and the rest stay); overwrite the motion, dynamic, hotwheel and single-LED records of all
slots (bytes 1172..1592) with the bytes of `img_00_R_341.bin`, the first read of a factory-fresh
controller. That image is 0xFF everywhere except the header (`gamepad_mode` 3, `cur_slot` 3), so
the template is "never written": motion is off, no LED theme set. Unless `cur_slot` is already 3, the same 2-byte write sets it to 3 (result `"active":null`, `0D` checked for 6; otherwise a re-created slot would silently become active). Write with the normal plan (and
commit), set LED effect `40 00 02` (Dynamic) and read it back, compare. The steps of the macros
stay in flash, out of reach; `macros_erased` is the number of macros removed. The LED effect default of the app is not
recorded in any image: Dynamic (2, the first theme) is a choice, not a finding. Stick/trigger
calibration lives on the second chip and is not touched. Result:
`{"slots_cleared":3,"led":"Dynamic","macros_erased":N,"motion":"off","verified":true}`.

## Open points

1. A/B and X/Y naming of the output masks: settled by an evdev test, the names are the printed ones (0x2000 A, 0x1000 B, 0x10 X, 0x20 Y). [V]
   The vendor app's table for deleted profiles has them crossed. Turbo targets are untested. P3 is L4
   and P4 is R4. [V]
2. `07 00/01` is only acknowledged by firmware 1.10. [V code]
3. Macros: upload, read-back, playback and delete work on the controller (firmware 1.10, dongle). [V]
   Step field `trigger`: the high byte is RT, the low byte does nothing, LT has none; the key bits
   0x4000 (LT) and 0x8000 (RT) press them. The vendor app writes LT high and RT low. A macro is bound
   to the button itself and replaces its mapping. After the last step everything is released. [V]
   A record with steps but key 0 is a macro without a start button. The firmware (1.10) looks at the
   first `total_cnt` records and starts one if `pressed & key != 0`, so key 0 never plays and leaves
   the mapping of every button alone; nothing but `04 01` and the resets erases the steps. [V code,
   not tried on the controller] The vendor app has no such state: it ignores the record when reading
   and clears it when it saves the profile. [V code]
   `total_cnt` is therefore the number of the last used record, not of the macros: macro 2 has to be
   found after macro 1 was deleted. With 1 there its button did nothing, with 2 it played it. [V] The
   vendor app and our versions up to 0.1.5 write the number of macros. When it reads a profile, the vendor
   app shows macros up to `total_cnt` too and skips records without a key, so a gap does it no harm. [V code]
   A hidden record ("Saving a macro") counts as a used one.
4. Feature bits other than 0x1, 0x8, 0x80, 0x100 are not confirmed on a controller; Turbo/Swap output values are
   untested. [H]
5. Whether the LED effect is per slot or global; `20 01` reply semantics (byte 18 vs byte 6). [?]
6. Partial writes outside the app's 12 writer shapes (e.g. a whole mapping record) are not used on purpose; the device was only tested with the app's shapes.
