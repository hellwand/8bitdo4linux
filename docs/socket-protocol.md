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

Planned (not in version 1): `profile list|get|set|…`, `firmware check|update …`, `settings …`.
Commands that talk to a device run through the daemon's single device worker, so a device
operation never interleaves with battery polling (polling pauses while it runs). Long-running
commands will report progress as events carrying the request `id` (`{"event":"progress","id":N,…}`).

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
- Fields may be added; clients ignore unknown fields. A breaking change raises `protocol`.

## Events (after `watch`)

`{"event":"state","state":{…state object…}}` on every change (device appears/disappears, battery
value or other field changes). Events have no `id` (except `progress`, see above).

## Access

SO_PEERCRED of each connection is checked when it is accepted: root is allowed; any uid with an
active, local (`Remote=false`) session on a seat in logind is allowed; optionally members of a
configured group (`--group` / `EIGHTBITDO4LINUX_GROUP`, off by default). Others get one error line
(`code: access_denied`) and the connection is closed.
