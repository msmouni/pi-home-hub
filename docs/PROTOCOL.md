# Socket protocol

Version 1. Clients connect to the UNIX stream socket `/run/pi-home/hub.sock` and exchange JSON objects, one per line, in UTF-8.

Clients must ignore the message types and fields they don't know. Adding some doesn't change the version.

Every message describes the full state of what it is about (a sensor, a device...), so it replaces the previous one with the same `id`. Times (`ts`, `since`, `permit_join_end`) are Unix times in milliseconds.

## Commands

Commands can have a `req` number, which is sent back in a `result` message. Without it, only errors are reported.

| Command                                                                 | Effect                                               |
| ----------------------------------------------------------------------- | ---------------------------------------------------- |
| `{"cmd":"subscribe"}`                                                   | Send the current state, then every change            |
| `{"cmd":"set","device":"0xa4…","on":true}`                              | Switch a device on or off                            |
| `{"cmd":"refresh"}`                                                     | Ask the devices for their state                      |
| `{"cmd":"permit_join","seconds":60}`                                    | Let new Zigbee devices join (up to 254 s), 0 to stop |
| `{"cmd":"history","sensor":"room1_htu21d","since":0,"max_points":1000}` | Get the readings of a sensor, in the result          |

`ok` means that the command was sent, not that the device obeyed: wait for the `device` message to show its new state. Commands are refused while Zigbee2MQTT is offline, never delayed.

For `history`, `since` (default 0) and `max_points` (default 1000, at most 5000) are optional. When there are more readings, some are skipped at regular intervals: those returned are always real ones, including the latest.

```json
{"type":"result","req":1,"ok":true}
{"type":"result","req":2,"ok":false,"error":"unknown device"}
{"type":"result","req":3,"ok":true,"readings":[{"ts":1798300719712,"values":{"humidity":50.0,"temperature":20.0}}]}
```

## State

After `subscribe`, the hub sends `hello`, the state of everything, then `ready`. Changes follow as they happen.

```json
{"type":"hello","protocol":1}
{"type":"sensor","id":"room1_htu21d","name":"Room 1","online":true,"ts":1798300719712,"values":{"humidity":50.0,"temperature":21.5}}
{"type":"zigbee","online":true,"permit_join_end":null}
{"type":"device","id":"0xa4…","name":"Desk lamp","kind":"switch","online":true,"controllable":true,"on":false,"values":{"power":0.0}}
{"type":"system","ts":1798300719468,"ip":"192.168.1.10","wifi":{"connected":true,"ssid":"Home"},"cpu_temp":52.0,"cpu_load":4.2,"ram_total_mb":3794,"ram_used_percent":12.5,"uptime_s":4233}
{"type":"ready"}
{"type":"device_removed","id":"0xa4…"}
```

- `sensor`: `ts` is null and `values` is empty until the first reading. The last values are kept when it goes offline. Usual values are `temperature` (°C), `humidity` (%) and `pressure` (hPa).
- `device`: `id` never changes, unlike `name`. `kind` is `switch`, `light` or `other`. `on` is null while unknown. `values` holds the measurements, such as `power` (W), `voltage` (V) and `current` (A).
- `zigbee`: `permit_join_end` is null when joining is disabled.
- `system`: anything that could not be read is null.

A client that doesn't read its messages is disconnected, so that it can't slow down the others. It should reconnect and subscribe again.
