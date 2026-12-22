# Socket protocol (version 1)

The daemon listens on a Unix stream socket, `/run/8bitdo4linux/8bitdo4linux.sock`
(world-connectable file; access is decided per connection, see "Access"). Clients: the
`8bitdo4linux` CLI, the desktop app, scripts.

Framing: UTF-8 JSON, one object per line (`\n`), both directions. A connection may carry any
number of requests; responses are matched by `id`.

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

Error codes: `access_denied`, `bad_request` (unparseable line or missing id/args),
`unknown_command`, `bad_args`, `no_device`, `device_busy`, `device_error`, `internal`.
`code` may be absent in old daemons; clients must rely on `ok` and show `error`.

## Commands

| args | result |
|---|---|
| `["version"]` | `{"daemon":"0.1.0","protocol":1}` |
| `["status"]` | the state object (below) |
| `["refresh"]` | triggers an immediate battery sample for all devices, then returns the new state |
| `["watch"]` | `{"subscribed":true}`, then the connection also receives events (below) until closed. The current state is sent immediately as the first event. |

Device commands (details, JSON shapes and the protocol behind them: [profile-protocol.md](profile-protocol.md)).
Slots are 0-based. Complex values travel as one JSON string argument. A trailing
`--device <id>` pair selects the controller when several are connected (implied with one).

| args | result |
|---|---|
| `["profile","list"]` | gamepad mode, `cur_slot`, per slot `{slot, valid, name, macros}` |
| `["profile","active"]` | `{"slot":0,"raw":0}`; `slot` is `null` if the controller reports none (`raw` >= 3). Read from the 20-byte header (`cur_slot`), the same place the vendor app uses |
| `["profile","get","<slot>\|all"]` | `{"slot":0,"profile":{…}}`, or the whole configuration for `all` |
| `["profile","set","<slot>","<Slot JSON>"]`, `["profile","delete","<slot>"]`, `["settings","set","<slot>","<merge patch>"]` | `{"plan":"empty\|partial\|full","writes":[{"offset":152,"len":8}],"verified":true}` |
| `["settings","led","get\|dynamic\|hotwheel\|custom\|off"]` | `{"effect":"Hotwheel"}`; setting also returns `"verified"` |
| `["macro","upload","<MacroUpload JSON>"]` | `{"slot":0,"index":1,"steps":39,"verified":true}` |
| `["macro","read","<slot>","<index>"]` | `{"slot","index","name","trigger","cycles","interval_ms","steps":[…]}` |
| `["rumble","test","<left 0-255>","<right 0-255>","<ms 1-5000>"]` | `{"left":128,"right":128,"ms":500}`; motors on, wait, then an explicit stop (command `08`, no ack exists) |

Rules for every device command:

- They run in the daemon's single device worker, one at a time; battery polling pauses while one
  runs and for 2 s afterwards, so a device operation never interleaves with a battery query.
- Every write reads the object just before, writes only what differs, reads it back and compares;
  `verified: false` means the controller accepted the writes but holds something else.
- One request at a time, each waits for its ack (1 s, 4 s for commit/erase). A missing ack stops the
  operation with `device_error`; nothing is retried, the dongle may be stuck.
- `device_busy` is returned during the settle time after a controller linked (the first
  seconds after linking are left alone, see README); try again shortly.
- `bad_args` for slot/index/JSON/range violations, also for `settings set` on a slot without a profile.
- Long operations send `{"event":"progress","id":N,"phase":"write","done":12,"total":40}` before the
  response (`id` is the request's; phases: `read`, `write`, `write profile`, `write macro`,
  `verify`, `read macro`). Only plans with more than 4 requests report.

## State object

```json
{
  "protocol": 1,
  "devices": [
    {
      "id": "410F57A651",
      "model": "ultimate2",
      "name": "8BitDo Ultimate 2 Wireless",
      "connection": "dongle",
      "battery_percent": 62,
      "charging": null,
      "firmware": "1.10",
      "colour": 1,
      "hidraw": "/dev/hidraw13"
    }
  ]
}
```

- `id`: stable per physical dongle/controller (USB serial); use it to address a device in later commands.
- `model`: model key of the daemon's model modules (`ultimate2`, more later).
- `connection`: `"dongle"` (2.4 GHz), `"cable"`, or `"unknown"` (version 1 daemons cannot tell them apart
  without sending more than the battery query; they are the same USB device 2dc8:310b).
- `battery_percent`: smoothed 0..100, or `null` if unknown (e.g. no reply over the cable).
- `charging`: `true`/`false` if known, else `null`.
- `firmware`: controller firmware as `"major.minor"`, or `null`.
- `profiles`: `null` until a profile command has read the controller's configuration, then
  `{"active":0,"names":["GTA",null,null],"rev":2}`. `active` is 0..2 or `null`; `names` has one entry per
  slot, `null` for a slot without a valid profile; `rev` increases after every write operation (also
  a failed one, which may have changed something), so a `state` event follows each change even when
  active slot and names stay the same. The daemon never reads the configuration on its own.
- Fields may be added; clients ignore unknown fields. A breaking change raises `protocol`.

## Events (after `watch`)

`{"event":"state","state":{…state object…}}` on every change (device appears/disappears, battery
value, profile summary or other field changes). Events have no `id` (except `progress`, see
above, which also reaches connections that sent the request only; clients match it by `id` and
must not take it for the response).

## Access

SO_PEERCRED of each connection is checked when it is accepted: root is allowed; any uid with an
active, local (`Remote=false`) session on a seat in logind is allowed; optionally members of a
configured group (`--group` / `EIGHTBITDO4LINUX_GROUP`, off by default). Others get one error line
(`code: access_denied`) and the connection is closed.
