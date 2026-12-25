# The backup file (version 1)

Written by `8bitdo4linux backup` and by the app (Maintenance, Backup), read by `8bitdo4linux restore` and the app.
Both use `crates/proto/src/backup.rs`. One JSON object, UTF-8, at most 2 MiB:

```json
{
  "format": "8bitdo4linux-backup",
  "version": 1,
  "saved": "2026-12-23 18:05 UTC",
  "tool": "0.2.0",
  "controller": {"model": "ultimate2", "firmware": "1.10", "store": "2.4 GHz"},
  "active": 0,
  "led": "Hotwheel",
  "slots": [
    {"profile": {<Slot JSON>}, "macros": [{<MacroUpload JSON>}, ...], "missing_macros": []},
    null,
    null
  ]
}
```

- `store`: `"2.4 GHz"` or `"Bluetooth"`, the profiles of that position of the controller's switch.
- `active`: the slot that was active (0-based), `null` for none. `led`: `Dynamic`, `Hotwheel`, `Custom` or `Off`.
- `slots`: always three, `null` for an empty one. A slot has the shape of a profile file of the app: Slot and
  MacroUpload as in [profile-protocol.md](profile-protocol.md), with the macros and their steps only under `macros`.
  The profile part names none of them; `slot` in a macro is always 0.
- `missing_macros`: names of macros that could not be read, because the switch was at BT or because saving them to the
  controller had been interrupted.
- Not in it: pairings, calibration, the settings of the extra functions (a ring light that is on, whatever effect it
  shows, is saved as the lighting effect `Off`), serial number, addresses.

`version` is raised when an older program could not restore the file correctly; it then refuses it. All fields have to
be there and no others. Checked before anything is sent: the ranges of the settings that are in use, lengths of names,
places, start buttons and number of steps of the macros, and that the active slot is not empty.

## Restoring

Only commands of the [socket protocol](socket-protocol.md) are used, and only for slots that differ:

1. `profile activate none`, so that no profile is used while it is written. This does not stop a macro that is
   playing: it stands still, and goes on when a profile with macros is active again. That is then in the new steps, or
   after an interruption in erased ones, which hold every button down (from the code of firmware 1.10, not tried). So
   if a profile on the controller has a macro that repeats without end, both programs say before that it has to be
   stopped with its button.
2. For each slot, `profile delete` if it is empty in the file, otherwise:
   1. `profile set` with everything but the macros, with the marker of an empty slot. The marker is sent before the
      rest, so half of this write is an empty slot too.
   2. `profile set` with the marker of a used slot. In the place of each macro there is an incomplete one, which
      nothing can start.
   3. `macro upload` for each macro. It checks the steps before it puts in the finished record.
3. `settings led`, if the effect differs. A ring light that is on differs from every effect in the file, also from `Off`.
4. `profile activate <slot|none> --persist`, always: it also saves what was not saved yet.

The first error ends it. Whatever was reached, a slot then holds the old profile, or nothing, or the new one with the
macros that are missing shown as incomplete. Restoring again compares anew and writes only what is still different.
Tested on a controller with firmware 1.10, over the dongle at 2.4G and with the cable at BT: what was read back was the
same as before. Switched off while the first macros of a slot were written, it had the slot before complete, that one
with incomplete macros, the next one as before and no active profile; restoring again repaired all of it.
