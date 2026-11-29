# epson-rs232-projector-network-bridge

Bare-metal firmware for a Raspberry Pi 2 Model B that puts an Epson projector's
RS-232 port on the network, built on [rpi-hal](https://github.com/joeferner/rpi-hal).
There is no Linux underneath it.

```
Home Assistant --MQTT--> broker <--MQTT--+
                                         |
Node-RED / basement --HTTP/JSON------> bridge --USB--> PL2303 --RS-232--> projector
```

Supports the Epson Home Cinema 5030UB (the EH-TW9200 family). Other ESC/VP21
projectors should mostly work, but their source codes differ.

## Hardware

| Part | |
|---|---|
| Board | Raspberry Pi 2 Model B (BCM2836/2837, 32-bit) |
| Network | On-board Ethernet (LAN9514), DHCP |
| Serial | Prolific PL2303 USB-to-RS-232 cable (`067b:2303`) in any USB jack, null-modem to the projector |
| Console | UART0 on GPIO14/15 (header pins 8/10), 115200 8N1 |

The PL2303 and the Ethernet chip share one USB bus, because the LAN9514 is the
hub the USB jacks hang off. The firmware brings both up in a single bus walk.

## Building

```sh
cargo install cargo-binutils rpi-loader
make            # target/kernel7.img
make test       # the ESC/VP21 protocol crate's tests, on the host
make pre-commit # build, fmt, clippy, test, kernel
```

> **rpi-hal comes from its `main` branch on GitHub** until a release carries
> what this board needs: the PL2303 driver, `net::Hardware::other_usb`,
> `console-ring`, the split-OUT and mailbox fixes (joeferner/rpi-hal
> #184–#189) and rpi-kickstart's shared `mqtt` session (#191). `Cargo.lock`
> pins the commit; `cargo update -p rpi-hal` moves it. See
> `[patch.crates-io]` in `Cargo.toml`.

## First card

```sh
cp epson.toml.example epson.toml   # set the MQTT broker
make sdcard                        # target/epson-sdcard.tgz
```

Unpack that onto a blank card's FAT32 boot partition. Plug in Ethernet and the
serial cable, then power up. The console shows the lease:

```
epson bridge 0.2.0: starting
serial: PL2303 (Hx) at address 4, 9600 8N1
net: using LAN9514
net: address 192.168.68.31/22 -- try http://192.168.68.31/
mqtt: connected to 192.168.68.10:31884 as epson-b827eb...
```

Give the board a DHCP reservation at `192.168.68.31`, the old bridge's address,
so Node-RED and the basement controller find it without changes.

## Updating over the network

```sh
make bundle HOST=epson.local          # kernel, firmware, config.txt, web pages
make bundle-kernel HOST=epson.local   # kernel only
```

Both keep `epson.toml` as the board has it. You can also edit the settings from
the web page at `http://epson.local/`. A change takes effect after a restart.

## HTTP API

The first three routes are the Linux bridge's routes, unchanged, including
their quirks. Node-RED (`basement-entertainment.json`) and the basement
controller depend on them.

| Route | Body | Reply |
|---|---|---|
| `GET /api/v1/status` | | `{"powerStatus":"lampOn","power":"on","source":"input3Hdmi"}`, read live from the projector |
| `POST /api/v1/power` | `{"power":"on"}` / `{"power":"off"}` | `{}` once the change has started |
| `POST /api/v1/source` | `{"source":"hdmi2"}` | `{}` once confirmed |
| `POST /api/v1/mute` | `{"mute":true}` | `{}` (picture mute) |
| `GET /api/v1/bridge` | | everything known, cached; never waits on the projector |
| `GET`/`POST /api/v1/config` | | settings |
| `POST /api/v1/restart` | | |
| `POST /api/v1/ota` | bundle | used by `make bundle` |

As before, a projector-side failure returns **`200 OK`** with
`{"message": "..."}`. Clients tell success from failure by the shape of the
body. A malformed request gets a real 4xx.

Source names are `input3Hdmi` (HDMI1), `hdmi2`, `input1` (Component),
`input2DSub15` (PC), `input2Rgb`, `input3DigitalRgb`, `video` and `videoRca`.
Power status names are `standbyModeNetworkOff`, `lampOn`, `warmup`,
`coolDown`, `abnormalityStandby` and `wirelessHdStandby`, plus
`standbyModeNetworkOn` and `unknown`, which the old bridge rejected.

## Home Assistant

With an `[mqtt]` table in `epson.toml`, the bridge publishes MQTT discovery
configs. Home Assistant then creates an **Epson projector** device with no
configuration on its side:

| Entity | |
|---|---|
| Power (switch) | `PWR ON` / `PWR OFF` |
| Source (select) | HDMI1, HDMI2, Component, PC, Video (RCA) |
| Picture mute (switch) | `MUTE ON` / `MUTE OFF` |
| Power status (sensor) | Standby / Warming up / On / Cooling down / Fault |
| Lamp hours (sensor, diagnostic) | |
| Error code (sensor, diagnostic) | `ERR?` after a fault |
| Serial link (binary sensor, diagnostic) | whether the projector answers |

The topics live under `epson/<hostname>/`: `status` (online/offline, also the
MQTT will), `state` (one retained JSON object), and `power/set`, `source/set`
and `mute/set` for commands. `device_name` in `[mqtt]` renames the device
(default "Epson projector"). The MQTT session is rpi-kickstart's `mqtt`
feature, shared with the IR receiver board. The broker must speak MQTT 5; for rumqttd in the
home cluster, that's port 31884.

## Layout

| Path | |
|---|---|
| `src/main.rs` | bring-up: console, heap, card, USB walk, network, tasks |
| `src/projector.rs` | the serial link, polling, power/source sequencing |
| `src/web.rs` | HTTP routes |
| `src/mqtt.rs` | Home Assistant entities, state and commands (the session is `rpi_kickstart::mqtt`) |
| `src/config.rs`, `src/storage.rs` | `epson.toml` on the SD card |
| `esc-vp21/` | the protocol: commands, reply framing, codes (host-tested) |
| `docs/epson-esc-vp21.md` | protocol reference, sources, and timing |
| `www/` | the web page |
