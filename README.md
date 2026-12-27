# Pi-Home Hub

Central program of the [Pi-Home](https://github.com/msmouni/pi-home-os) system. It is the only one to know where the data comes from:

```
sensors-node (ESP32) ──MQTT──┐                       ┌─> pi-home-dashboard
Zigbee2MQTT <──────────MQTT──┼─> pi-home-hub <─UNIX──┼─> pi-home-lafvin-ui
CPU, memory, network ────────┘                socket └─> pi-home-display
```

* It collects the readings of the sensors, and keeps their history in memory.
* It follows and controls the [Zigbee2MQTT](https://www.zigbee2mqtt.io/) devices.
* It shares all of it with the other programs through a UNIX socket, described in [docs/PROTOCOL.md](docs/PROTOCOL.md).

## Usage

```sh
cargo run -- hub.toml     # /etc/pi-home/hub.toml by default
cargo test
cargo build --release --target aarch64-unknown-linux-gnu   # for the Pi
```

See [hub.example.toml](hub.example.toml) for the configuration. Sensors have to be declared there, Zigbee devices are discovered.

To see what it sends, or to try a command:

```sh
(echo '{"cmd":"subscribe"}'; cat) | socat - UNIX-CONNECT:/run/pi-home/hub.sock
```

Devices are shown as online until Zigbee2MQTT says otherwise, which requires its [availability](https://www.zigbee2mqtt.io/guide/configuration/device-availability.html) option.
