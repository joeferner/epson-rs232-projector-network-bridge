# Epson ESC/VP21 over RS-232: reference for the 5030UB (EH-TW9200 family)

Reference for the firmware's protocol module. Target: **Epson PowerLite Home Cinema 5030UB**
(US). Epson lists it in one command-list column with 5030UBe, 5025UB, Pro Cinema 6030UB / 4030
and EH/CH-TW9200(W), TW8200(W), TW7200 [E2]. The link is a PL2303 USB-to-RS-232 cable at 9600 8N1.

Notation: `\r` = CR = `0x0D`, `\n` = LF = `0x0A`, `:` = `0x3A`. Everything on the wire is
7-bit ASCII.

Confidence tags used throughout:

| Tag | Meaning |
|---|---|
| **[TW9200 sheet]** | Stated in Epson's per-model command list for this exact model family (E2). Strongest source. |
| **[Epson generic]** | Stated in an Epson ESC/VP21 guide that is not specific to this model (E1, E3, E4). |
| **[sibling]** | Stated by Epson for a neighbouring model (TW9000/5010, TW9100/5020UB, TW9300/5040UB), not this one. |
| **[observed]** | Seen on the real basement 5030UB through the old bridge (L1, L2). |
| **[3rd party]** | Taken from open-source implementations or blogs only. |
| **UNVERIFIED** | No source, or sources disagree. Check on hardware before relying on it. |

---

## 1. Sources

| ID | Source | What it contributes |
|---|---|---|
| E1 | Epson, *ESC/VP21 Command Guide* Rev C (14 Feb 2024, combined business and home). Inside `escvp21all_en_revw_20260831.zip`: <https://files.support.epson.com/pdf/escvp21/escvp21all_en_revw_20260831.zip> (license page: <https://epson.com/Support/wa00573>, linked from the 5030UB support page <https://epson.com/Support/Projectors/Cinema-Series/Epson-PowerLite-Home-Cinema-5030UB/s/SPT_V11H585020>) | Serial settings, cable type, framing, which commands each state accepts, timing, ERR? codes |
| E2 | Epson, *ESC/VP21 Command List* Rev W (`.xlsx`, same zip), sheet **"TW9200"** | The authoritative per-model command, PWR, SOURCE, KEY, CMODE and ASPECT tables for the 5030UB |
| E3 | Epson, *ESC/VP21 Command User's Guide for Home Projectors* rev J: <https://files.support.epson.com/pdf/pltw1_/pltw1_cm.pdf> (older rev H: <https://www.epson.com.au/d/pub/epson/drivers/h_escvp21_e_h.pdf>) | Home-model SOURCE tables up to TW9000/TW9000W, framing, serial settings |
| E4 | Epson, *ESC/VP21 Command User's Guide for Business Projectors* rev P: <https://download.epson.eu/pub/download/3729/epson372924eu.pdf> | PWR code meanings, timing (40/70/100 s lamp ignition), abnormal-state behaviour, generic command semantics |
| E5 | Epson, *PowerLite Home Cinema 5030UB/5030UBe User's Guide*: <https://files.support.epson.com/docid/cpd3/cpd39809.pdf> | Rear panel (RS-232C port), inputs, color modes, aspect modes, Power Consumption, status lights |
| E6 | Epson 5020UB user manual, "ESC/VP21 Command Codes" page: <https://www.manualsdir.com/manuals/83026/epson-5020ub.html?page=91> | "9-pin null modem serial cable" for the predecessor model |
| O1 | openHAB `epsonprojector` binding: <https://github.com/openhab/openhab-addons/tree/main/bundles/org.openhab.binding.epsonprojector> (`EpsonProjectorDevice.java`, `connector/EpsonProjectorSerialConnector.java`, `enums/*.java`) | Real-world serial framing, timeouts, value mappings, ERR? decoding |
| P1 | `epson-projector` Python library (used by Home Assistant): <https://github.com/pszafer/epson_projector> (`dev` branch: `const.py`, `projector_serial.py`, `lock.py`) | Real-world serial framing, busy-lock timings |
| H1 | Home Assistant `epson` integration: <https://github.com/home-assistant/core/tree/dev/homeassistant/components/epson> (`media_player.py`) | How HA polls (PWR?, then CMODE?/SOURCE?/VOL? only when PWR=01) |
| S1 | SoftControl blog, "Epson Projector RS232 Commands": <https://softcontrol.io/en/blog/epson-projector-rs232-commands> | Null-modem pin mapping |
| L1 | `tmp/home/rooms/basement/docs/epson-projector.md` (this workspace) | Observed behaviour on the real 5030UB |
| L2 | Old implementation: `git show master:src/epson_codec.rs`, `master:src/epson_serial_port.rs` | What has been working in production |

---

## 2. Physical layer

### 2.1 Serial settings

| Parameter | Value | Source |
|---|---|---|
| Baud | 9600 (default) | [Epson generic] E1, E3, E4; [TW9200 sheet] `SPEED?` returns `00` = 9600 |
| Data bits | 8 | E1, E3, E4 |
| Parity | None | E1, E3, E4 |
| Stop bits | 1 | E1, E3, E4 |
| Flow control | None (no RTS/CTS, no XON/XOFF) | E1, E3, E4 |
| Projector connector | D-Sub 9-pin **male**, labelled "RS-232C" | E1; rear-panel item 7 in E5 |

**Baud can be changed.** The 5030UB supports `SPEED xx` (`00` 9600, `01` 19200, `02` 38400,
`03` 57600) over RS-232 only [TW9200 sheet]. If the projector stops answering at 9600, someone may
have changed it. The firmware should never send `SPEED`. A recovery path could probe the other rates.
Whether the setting survives a power cycle is UNVERIFIED.

### 2.2 Cable and pinout

The cable is **crossover (null modem)** [Epson generic E1: "Cable type: Crossover (null modem)
cable"; E6 for the 5020UB: "9-pin null modem serial cable"]. The pin drawing in E1 is an image
that did not extract. The mapping below is the standard DE-9 DTE-to-DTE crossover, confirmed by S1
[3rd party]:

| Projector DE-9 (male) pin | Signal | Host DE-9 pin | Signal |
|---|---|---|---|
| 2 | RD (receive) | 3 | TD (transmit) |
| 3 | TD (transmit) | 2 | RD (receive) |
| 5 | GND | 5 | GND |

Only 2, 3 and 5 are needed. With no flow control, the PL2303 should not wait for CTS/DSR.

PL2303 cables are normally DTE with a **male** DE-9, and the projector is also male. So you need a
null-modem adapter **and** a female-female gender changer, or one female-female null-modem
adapter. A straight-through cable or straight gender changer alone will not work: TD meets TD
and nothing is received. The old bridge has worked on this projector [observed], so its existing
cabling is evidently correct.

---

## 3. Framing

### 3.1 What Epson specifies

| Item | Specification | Source |
|---|---|---|
| Command terminator | CR (`0x0D`). "Add a Carriage Return (CR) code (0Dh) to the end of each command" | [Epson generic] E1 §3, Epson online command-list pages |
| Set command | `<CMD> <param>\r`, e.g. `PWR ON\r`, `SOURCE 30\r`. Exactly one space separates command and parameter. Multi-parameter commands also use single spaces (`POPMEM 02 01`) | E1 §3.1, E2 |
| Set reply | `:` (bare colon, no CR before or after) once the command has executed | E1 §3.1 |
| Get (query) command | `<CMD>?\r`, e.g. `PWR?\r` | E1 §3.2 |
| Get reply | `<CMD>=<value>\r:`, e.g. `PWR=01\r:` | E1 §3.2; E2 "How to send command" sheet (`:PWR?` then `:PWR=03`); `:LAMP=1234` |
| Null command | `\r` alone. Reply `:`. "Can be used to confirm that the projector is in operation" | E1 §3.3 |
| Illegal / refused command | `ERR\r:` | E1 §3.4, E4 §2.4 |
| Echo | None. Epson does not document echo, and no implementation strips one [O1, P1, L2]. | UNVERIFIED on hardware, but consistent across sources |
| Unsolicited output | Epson's online command-list pages (e.g. <https://files.support.epson.com/docid/cpd6/cpd65864/EN/Monitoring/Reference/esc_vp21_command_list.html>, a business model) say: "When the projector's power has turned on, a colon ':' is returned". So a `:` may arrive with no command pending. openHAB also rejects replies starting `IMEVENT`, which some networked models send asynchronously [O1]. The 5030UB has no network, so `IMEVENT` is not expected. | Partly UNVERIFIED |
| Case | Epson writes commands and hex parameters in upper case (`SOURCE A0`, `CMODE 0C`). | [Epson generic] |

The `:` is the **ready prompt**. It is the only reliable end-of-reply marker. A query reply is
the value line followed by the prompt. A set reply is just the prompt. Read until `:`.

### 3.2 Byte-level examples

```
host -> PJ:  50 57 52 3F 0D                  "PWR?\r"
PJ -> host:  50 57 52 3D 30 31 0D 3A         "PWR=01\r:"

host -> PJ:  53 4F 55 52 43 45 20 33 30 0D   "SOURCE 30\r"
PJ -> host:  3A                              ":"

host -> PJ:  53 4F 55 52 43 45 3F 0D         "SOURCE?\r"   (in standby)
PJ -> host:  45 52 52 0D 3A                  "ERR\r:"

host -> PJ:  0D                              "\r"          (null command)
PJ -> host:  3A                              ":"
```

### 3.3 CR vs CR LF

| Implementation | Terminator sent |
|---|---|
| Epson (E1) | `\r` |
| `epson-projector` / Home Assistant (P1) | `\r` (`CR = "\r"`, hello is `"\r"`) |
| openHAB (O1) | `\r\n` |
| Old bridge (L2) | `\r\n` |

Both work in practice [observed for `\r\n` on this projector; 3rd party for `\r`]. What the projector
does with the trailing `\n` is UNVERIFIED. It is probably ignored, but it could be parsed as the start
of the next command or as a second null command that produces an extra `:`. The old decoder strips
any number of leading `:` from a line (`while line.starts_with(b":")`), which would hide a doubled
prompt. **Recommendation:** send only `\r`, as Epson specifies, and keep the decoder tolerant of stray
`:` bytes.

### 3.4 Decoder rules for the firmware

1. Accumulate bytes. A reply is complete when `:` arrives.
2. Strip any `\r`, `\n` and leading `:` from the text before the final `:`. What remains is either
   empty (set acknowledged, or a null/unsolicited prompt), `ERR` (refused), or `KEY=VALUE`.
3. Tell **`ERR`** (exact match, command refused) apart from **`ERR=xx`** (the reply to `ERR?`).
4. Split `KEY=VALUE` at the first `=`. Check that `KEY` matches the command sent. If it does not,
   the reply is stale: drop it and keep reading until the timeout.
5. Some values have several space-separated fields (`ASPECT?` in Auto mode, see §6). Split on space.
6. Hex-coded values (PWR, SOURCE, CMODE, ASPECT, LUMINANCE, ERR) are two upper-case hex digits.
   Parse case-insensitively anyway. Numeric values (LAMP, BRIGHT, ...) are decimal.
7. Bytes received while no command is outstanding (an unsolicited `:`) should be discarded. The old
   bridge also flushed its RX buffer before each command [L2]. That is fine as long as it never
   flushes while a reply is outstanding (see §8 on the late `:` after `PWR ON`).

---

## 4. Wake behaviour

| Claim | Status |
|---|---|
| A bare `\r` (null command) returns `:` and confirms that the projector is alive | [Epson generic] E1 §3.3 |
| In standby (Communication Off), the projector accepts `PWR ON`, `AMX`, `PWR?`, `LAMP?`, `SNO?` | [Epson generic] E1 §4.1 |
| "The first command can be sent anytime and the subsequent commands should be sent after receiving a colon" | [Epson generic] E1 §4.2 |
| "The serial receiver is asleep in standby and any line wakes it" (L1) | **UNVERIFIED**. No Epson document describes a receiver sleep or a wake sequence. P1 sends `\r` on open and waits for `:`. The old bridge sent `\r\n` on open. Both are harmless. |
| The first command after a long idle period is sometimes lost | **UNVERIFIED** folklore. A null command before the real command removes the risk. |

**Recommendation:** on port open, and before the first command after more than about 60 s of
silence, send `\r` and wait up to 1 s for `:`. Then send the real command. If nothing arrives, report
the link as down; do not treat it as "projector off".

---

## 5. Errors

### 5.1 `ERR` (command refused)

`ERR\r:` means the command was malformed, unsupported on this model, or not allowed in the current
state [Epson generic E1, E4: "All projectors returns 'ERR' when the command format is not good ...
when the projector is not ready to reply the command"]. In E2, "N/A" means "Return ERR". The reply
carries no detail. On the 5030UB, observed ERR causes are [observed L1]:

- `SOURCE?` or `SOURCE xx` in standby.
- `PWR ON` during cool-down.

E4 adds that a `SOURCE` command can return `ERR` if the input signal changes during signal
recognition.

### 5.2 `ERR?` (error status query)

| Item | Value |
|---|---|
| Command | `ERR?\r` |
| Reply | `ERR=xx\r:`, `xx` = two hex digits [3rd party O1 parses it as hex after `=`; S1 gives `ERR=00`] |
| 5030UB support | **Not listed in the TW9200 sheet** (E2). E1 lists `ERR?` as executable in standby ("Home model only"), warm-up, cool-down, abnormal standby and error states. Treat it as expected but **UNVERIFIED**. If it returns `ERR`, fall back to reporting the PWR code only. |
| When it means something | After `PWR=05` (abnormal standby), or after a failed `PWR ON` |

Error codes [Epson generic E1 §5; identical lists in E4 and O1 `ErrorMessage.java`]. Not every code
applies to every model. Lamp-model-relevant codes are in bold:

| Code | Meaning |
|---|---|
| **00** | No error, or the error has been recovered |
| **01** | Fan error |
| **03** | Lamp failure at power on |
| **04** | High internal temperature error |
| **06** | Lamp error |
| **07** | Lamp cover door open |
| 08 | Cinema filter error |
| 09 | Electric dual-layered capacitor disconnected |
| **0A** | Auto iris error (the 5030UB has an auto iris) |
| 0B | Subsystem error |
| **0C** | Low air flow error |
| 0D | Air filter air-flow sensor error |
| **0E** | Power supply unit error (ballast) |
| 0F | Shutter error |
| 10 | Cooling system error (Peltier element) |
| 11 | Cooling system error (pump) |
| 12 | Static iris error |
| 13 | Power supply unit error (disagreement of ballast) |
| 14 | Exhaust shutter error |
| 15 | Obstacle detection error |
| 16 | IF board discernment error |
| 17 | Communication error of stack projection function |
| 18 | I2C error |
| 1A | Lens shift error |
| 1B | Quartz/polarizer error |
| 1C | No lens error |
| 1D | Subsystem error 2 |
| 1E | Power supply voltage error |
| 1F | Other error |

E4 §5.3: in an **abnormal state** (lamp failure, over-temperature) the projector "does not execute
commands nor return a colon". On several models, `PWR ON` becomes possible again 130 s after the
abnormal state began. Expect timeouts, not `ERR`, while the projector is in that condition.

---

## 6. Command table (5030UB)

Column key: **Set** and **Query** are what to send, without the `\r`. **Reply** is the text before
the final `:`. Set commands reply with an empty line (just `:`). "Sheet" is the support status in the
TW9200 sheet (E2, RS-232 column).

### 6.1 Power, input, status: needed for Home Assistant

| Function | Set | Query | Reply | Values | Sheet |
|---|---|---|---|---|---|
| Power | `PWR ON`, `PWR OFF` | `PWR?` | `PWR=xx` | §7.1 | OK |
| Input source | `SOURCE xx` | `SOURCE?` | `SOURCE=xx` | §7.2 | OK |
| Lamp hours | - | `LAMP?` | `LAMP=n` | Decimal hours, 0..65535 [E4]. The OSD shows hours per Power Consumption mode [E5]. Whether `LAMP?` returns a total or a weighted figure is **UNVERIFIED**. | OK |
| Serial number | - | `SNO?` | `SNO=<string>` | ASCII serial. The exact length/format is **UNVERIFIED** (O1 takes everything after `=`). | OK |
| Error status | - | `ERR?` | `ERR=xx` | §5.2 | **not listed** (UNVERIFIED) |
| A/V mute ("Blank") | `MUTE ON`, `MUTE OFF` | `MUTE?` | `MUTE=ON` / `MUTE=OFF` | Blanks the picture. **It is not audio mute.** | OK |
| Blank screen colour | `MSEL 00/01/02` | `MSEL?` | `MSEL=xx` | 00 black, 01 blue, 02 user logo | OK |
| Power consumption (lamp mode) | `LUMINANCE 00` / `LUMINANCE 01` | `LUMINANCE?` | `LUMINANCE=xx` | 00 Normal, 01 ECO. The OSD names it "Power Consumption" [E5]. | OK |
| Color mode | `CMODE xx` | `CMODE?` | `CMODE=xx` | §7.3 | OK |
| Aspect | `ASPECT xx` | `ASPECT?` | `ASPECT=xx`, or `ASPECT=x1 x2` in Auto (x1 mode, x2 the ratio Auto picked) | 5030UB: 00 Normal, 30 Auto, 40 Full, 50 Zoom. 6030UB only: 80 Anamorphic, 90 H squeeze. | OK |
| Remote key | `KEY xx` | - | `:` | §7.4 | OK |
| Volume | `VOL n` | `VOL?` | - | **Not supported.** The 5030UB has no speaker, so it returns `ERR`. The TW9200 sheet does not list `VOL`. | absent |
| Freeze | `FREEZE ON/OFF` | `FREEZE?` | - | **Not supported**: absent from the TW9200 sheet, and N/A on the TW9000/TW9100 siblings. Expect `ERR`. | absent |

### 6.2 Picture adjustments

All of these take `0-255`, or `INC` / `DEC` / `INIT` for set only, and reply with a decimal value
[TW9200 sheet]. The 0-255 value is a normalized scale. The OSD shows a small signed range, and the
projector maps each OSD step to a fixed 0-255 value. Exact step tables for the 5030UB are
**UNVERIFIED**. openHAB uses, for example, OSD -24..+24 mapped to `0,5,10,15,20,26,...,250` (a
48-step table) for BRIGHT/CONTRAST, and -32..+32 mapped to a 64-step table for DENSITY/TINT [O1].
Read the value back after setting it, because the projector snaps to the nearest step.

| Function | Set | Query | Reply |
|---|---|---|---|
| Brightness | `BRIGHT n` | `BRIGHT?` | `BRIGHT=n` |
| Contrast | `CONTRAST n` | `CONTRAST?` | `CONTRAST=n` |
| Color saturation | `DENSITY n` | `DENSITY?` | `DENSITY=n` |
| Tint | `TINT n` | `TINT?` | `TINT=n` |
| Sharpness | `SHARP n x2` (x2: 00 standard, 01 high-pass gain, 02 low-pass gain, 03 both, 04 H accent, 05 V accent) | `SHARP? x2` | `SHARP=n` (single-arg `SHARP n` / `SHARP?` = N/A) |
| Color temperature | `CTEMP n` | `CTEMP?` | `CTEMP=n` |
| Skin tone | `FCOLOR n` | `FCOLOR?` | `FCOLOR=n` |
| Offset R/G/B | `OFFSETR n`, `OFFSETG n`, `OFFSETB n` | `OFFSETR?` etc. | `OFFSETR=n` |
| Gain R/G/B | `GAINR n`, `GAING n`, `GAINB n` | `GAINR?` etc. | `GAINR=n` |
| Gamma | `GAMMA xx` (20 = +2, 21 = +1, 22 = 0, 23 = -1, 24 = -2, F0 custom) | `GAMMA?` | `GAMMA=xx` |
| Gamma step | `GAMMALV x1 n` (x1 00-08 = tone 1-9) | `GAMMALV? x1` | `GAMMALV=n` |
| Noise reduction | `NRS xx` (01 off, 02-04 setting 1-3) | `NRS?` | `NRS=xx` |
| Super-resolution | `SUPERRES xx` (00-05) | `SUPERRES?` | `SUPERRES=xx` |
| Frame interpolation | `MCFI xx` (00 off, 01 low, 02 normal, 03 high) | `MCFI?` | `MCFI=xx` |
| Image processing | `IMGPROC 01/02` (fine/fast) | `IMGPROC?` | `IMGPROC=xx` |
| Overscan | `OVSCAN xx` (00 off, 01-04 = 2-8 %, A0 auto) | `OVSCAN?` | `OVSCAN=xx` |
| Color gamut (6030UB only) | `CGAMUT 01/02/03` | `CGAMUT?` | `CGAMUT=xx` |
| H/V position, tracking, sync | `HPOS n`, `VPOS n`, `TRACKING n`, `SYNC n` | `...?` | `...=n` |
| Vertical keystone | `VKEYSTONE n` | `VKEYSTONE?` | `VKEYSTONE=n` |

### 6.3 Installation and memory

| Function | Set | Query | Values |
|---|---|---|---|
| Rear projection | `HREVERSE ON/OFF` | `HREVERSE?` | ON / OFF |
| Ceiling mount | `VREVERSE ON/OFF` | `VREVERSE?` | ON / OFF |
| Illumination (status LEDs) | `ILLUM 00/01` | `ILLUM?` | 00 off, 01 on |
| Standby confirmation prompt | `STANDBYCONF 00/01` | `STANDBYCONF?` | 00 off, 01 on |
| Menu position/colour | `MENUDISP mode param` | `MENUDISP? mode` | see E2 |
| Product code display | `PRODUCT 00/01` | `PRODUCT?` | 00 off, 01 on |
| Recall memory | `POPMEM 02 xx` | - | xx = 01..0A (memory 1-10) |
| Save memory | `PUSHMEM 02 xx` | - | as above |
| Erase memory | `ERASEMEM x1 xx` | - | x1 01 all, 02 advanced |
| Factory reset | `INITALL` | - | **Do not expose.** |
| Baud rate | `SPEED xx` | `SPEED?` | 00 9600, 01 19200, 02 38400, 03 57600. **Do not expose** (§2.1). |
| Color select | - | `CSEL?` | 07 = RGB/RGBCMY |

### 6.4 3D

| Command | Status on 5030UB |
|---|---|
| `3DIMENSION x1 [x2]` / `3DIMENSION? x1` (x1 01 = 3D display on/off, 02 = 2D-to-3D conversion 00-03, 03 = 3D format 00 auto / 01 2D / 02 side-by-side / 03 top-bottom) | **Absent from the TW9200 sheet.** Listed as OK on the predecessors TW9000/5010 and TW9100/5020UB [sibling]. **UNVERIFIED.** Try it, and treat `ERR` as unsupported. |
| `3DMODE`, `3DFORMAT`, etc. | Not found in any Epson source for this family. Do not use. |
| `KEY 9D` (2D/3D toggle), `KEY 9E` (2D), `KEY 9F` (3D), `KEY AA` (3D Format menu) | OK [TW9200 sheet]. This is the supported way to control 3D, without readback. |
| 3D color modes `CMODE 17/18/19` | OK [TW9200 sheet]. They apply when 3D is active [E5]. |

---

## 7. Code tables

### 7.1 `PWR?` status (5030UB)

From the TW9200 sheet [E2] verbatim: `00 Standby Mode (Network OFF) / 01 Lamp ON / 02 Warmup /
03 Cool down / 05 Abnormality standby / 07 WirelessHD Standby`.

| Code | State | Meaning | On/off for HA | Commands accepted (E1 §4.1, generic) |
|---|---|---|---|---|
| `00` | Standby | Lamp off, idle | off | `PWR ON`, `PWR?`, `LAMP?`, `SNO?`, `AMX`, (`ERR?` home models) |
| `01` | Lamp on | Normal operation | on | All |
| `02` | Warm-up | Lamp striking or initializing after `PWR ON` | on (transitional) | `PWR?`, `LAMP?`, `SNO?`, `ERR?`, `SOURCE`, `SOURCE?`, `HREVERSE?`, `VREVERSE?`, `PWR ON` (colon only) |
| `03` | Cool-down | Fans running after `PWR OFF`. **`PWR ON` is refused (`ERR`)** [observed] | off (transitional) | `PWR?`, `LAMP?`, `SNO?`, `ERR?`, `AMX`, `PWR OFF` (colon only) |
| `04` | Standby, network on | **Not listed for this model.** Business/networked models only [E4, sibling TW9300]. Decode it as "standby" if it ever appears. | off | - |
| `05` | Abnormal standby | Shut down on a fault. Query `ERR?`. | off + problem | `PWR ON`, `PWR OFF`, `PWR?`, `LAMP?`, `SNO?`, `ERR?` |
| `07` | WirelessHD standby | Listed for the TW9200 family. Realistically only on the W/UBe variants with the WirelessHD transmitter. **UNVERIFIED** on a plain 5030UB. | off | - |
| `09` | AV standby | Not listed for this model (O1 enum only). Decode as "standby". | off | - |
| other | - | Unknown | report raw | - |

### 7.2 `SOURCE` codes (5030UB)

From the TW9200 sheet [E2]. Physical inputs per E5: HDMI1, HDMI2, Component (3 RCA), Video (RCA),
PC (VGA D-Sub 15). WirelessHD exists only on the 5030UBe/TW9200W.

| Code | Input | Signal | Sheet status | Old impl name (L2) |
|---|---|---|---|---|
| `10` | Component (INPUT1) | Cycle within 1x | OK | `input1` |
| `14` | Component | YCbCr | OK | - |
| `15` | Component | YPbPr | OK | - |
| `1F` | Component | Auto | OK | - |
| `20` | PC (INPUT2, D-Sub 15) | Cycle within 2x | OK | `input2DSub15` |
| `21` | PC | RGB | OK | `input2Rgb` |
| `30` | **HDMI1** (INPUT3) | Cycle within 3x | OK | `input3Hdmi` |
| `31` | HDMI1 | Digital-RGB | (listed in parentheses) | `input3DigitalRgb` |
| `33` | HDMI1 | RGB-Video | (parentheses) | - |
| `34` | HDMI1 | YCbCr | (parentheses) | - |
| `35` | HDMI1 | YPbPr | (parentheses) | - |
| `40` | Video | Cycle within 4x | OK | `video` |
| `41` | Video (RCA) | Composite | OK | `videoRca` |
| `A0` | **HDMI2** | Cycle | OK | `hdmi2` |
| `A1` | HDMI2 | Digital-RGB | (parentheses) | - |
| `A3` | HDMI2 | RGB-Video | (parentheses) | - |
| `A4` | HDMI2 | YCbCr | (parentheses) | - |
| `A5` | HDMI2 | YPbPr | (parentheses) | - |
| `D0` | WirelessHD (5030UBe / TW9200W only) | Cycle | OK | - |
| `D1`, `D3`, `D4`, `D5` | WirelessHD | Digital-RGB / RGB-Video / YCbCr / YPbPr | (parentheses) | - |
| `F0` | Cycle through all sources | - | OK (set only, presumably) | - |
| `F1` | Cycle PC sources | - | OK | - |
| `F2` | Cycle video sources (HDMI1, HDMI2, WirelessHD, Component, Video) | - | OK | - |

Notes:

- The sheet puts some entries in parentheses with no "OK". **UNVERIFIED reading:** these are
  signal-format sub-codes that `SOURCE?` may *report* for the detected signal, rather than codes to
  set. A decoder must accept every code in the table, and should map `3x` to HDMI1, `Ax` to HDMI2,
  `Dx` to WirelessHD, `1x` to Component, `2x` to PC and `4x` to Video by the high nibble, without
  failing on unknown low nibbles.
- For **setting**, use the "cycle" codes: `30` HDMI1, `A0` HDMI2, `10` Component, `20` PC,
  `41` Video. HA's library uses `30`, `A0`, `10`, `40`/`41` [P1].
- `SOURCE?` in standby returns `ERR` [observed]. Per E1, `SOURCE` and `SOURCE?` are accepted
  during warm-up.

### 7.3 `CMODE` color modes (5030UB)

From the TW9200 sheet [E2]. Names are from E5.

| Code | Mode | Note |
|---|---|---|
| `06` | Dynamic | 2D |
| `07` | Natural | 2D |
| `0C` | Living Room (Epson sheet: "Living"). HA's library calls `0C` "Bright Cinema", the name used on other models. | 2D |
| `13` | THX | THX-certified model only (6030UB/TW9200). **UNVERIFIED** on the 5030UB; E5 says "Natural or THX". |
| `15` | Cinema | 2D |
| `17` | 3D Cinema | 3D |
| `18` | 3D Dynamic | 3D |
| `19` | 3D THX | THX model only |
| `20` | B&W Cinema | 2D |

### 7.4 `KEY` codes (5030UB)

`KEY xx\r`, reply `:` [TW9200 sheet]. The sheet lists two groups, both sent with `KEY`:

| Code | Key | | Code | Key |
|---|---|---|---|---|
| `01` | Power (main unit) | | `3B` | Power ON (remote) |
| `03` | Menu (main unit) | | `6C` | Power OFF (remote) |
| `05` | Esc (main unit) | | `3C` | Menu |
| `16` | Enter (main unit) | | `3D` | Esc |
| `35` `36` `37` `38` | Up / Down / Left / Right (main unit) | | `49` | Enter |
| `48` | Source (main unit) | | `58` `59` `5A` `5B` | Pointer Up / Down / Left / Right |
| `4D` | HDMI1 | | `40` | HDMI2 |
| `43` | Component | | `44` | PC |
| `46` | Video | | `A2` | WirelessHD |
| `3E` | A/V Mute (Blank) | | `3F` | Color Mode |
| `20` | Aspect | | `9A` | Aspect Normal |
| `9B` | Anamorphic | | `9C` | H Squeeze |
| `9D` | 2D/3D | | `9E` | 2D |
| `9F` | 3D | | `AA` | 3D Format |
| `A5` | Auto Iris | | `4B` | Pattern |
| `61` | Memory | | `27` | PinP |
| `84` | User | | `88` | Default |
| `89` | RGBCMY | | `8C` | Super Resolution |
| `8D` | Frame Interpolation | | `8E` | HDMI Link |
| `56` / `57` | Volume + / - (HDMI-Link target) | | `D8` | Mute (HDMI-Link target) |
| `D1` `D2` `D3` | Play / Stop / Pause (HDMI-Link) | | `D4` `D5` | Rewind / Fast-forward |
| `D6` `D7` | Backward / Forward | | `D9` | Link Menu |

---

## 8. Timing and pitfalls

### 8.1 Durations

| Item | Value | Source / status |
|---|---|---|
| Colon after `PWR ON` | Within **40 s** on first lamp strike, 70 s on second, 100 s on third. After 3 failures: lamp failure. | [Epson generic] E4 §5.2 note 1 |
| `PWR ON` execution time | "See target product sheet". The TW9200 sheet gives none. The successors TW9300/TW9400 say **30 s** "after displaying the logo". | [sibling] E2 |
| Commands after `PWR ON` | "After receiving the PWR ON command, the next command cannot be responded to for a certain period ... if you send the following command before receiving the colon, the projector may not respond." | [Epson generic] E1 §4.2 |
| Warm-up until a picture appears | Not specified for the 5030UB. The status light flashes blue until warmed up [E5]. Optical warm-up for focus is "30 minutes" [E5]. That figure is for picture accuracy, not protocol. | **UNVERIFIED** (seconds). Typically 20-40 s for UHE lamps. |
| `PWR OFF` | "Projectors execute the PWR OFF command after they start completely". If sent during warm-up it is deferred or ignored until the lamp is up. Execution time on TW9300/9400: 0 s normally, 20 s with a high-temp warning, 300 s after a high-temp error, 90 s after other errors. | [Epson generic] E1 §4.2; [sibling] E2 |
| Cool-down duration (`PWR=03`) | Not specified. openHAB allows 130 s for `PWR OFF` and blocks commands for 10 s after its colon. P1 locks 10 s. | **UNVERIFIED.** Poll until `PWR=00`. |
| `SOURCE` | Colon within **5 s** with a stable sync signal, possibly longer if unstable. | [Epson generic] E1 §4.2, E4 |
| All other commands | **3 s** | [Epson generic] E1 §4.2 |
| Abnormal state | No colon at all. `PWR ON` possible again about 130 s after the fault. | [Epson generic] E4 §5.3 |
| openHAB waits | Default 5 s per reply, `PWR ON` 100 s, `PWR OFF` 130 s. Refuses further commands for 5 s after `PWR ON` and 10 s after `PWR OFF`. | [3rd party] O1 |
| HA library locks | `PWR ON` 40 s, `PWR OFF` 10 s, `SOURCE` 5 s (older versions also used 3 s for everything else). | [3rd party] P1 |

### 8.2 Pitfalls

| Pitfall | Detail |
|---|---|
| **One command in flight, strictly** | E1: send the next command only after the previous `:`. There are no sequence numbers or IDs, so overlapping commands make replies impossible to attribute. All callers (MQTT handlers, the poller) must go through a single queue. |
| **Late `:` after `PWR ON`** | The `:` for `PWR ON` can take up to about 100 s (E4). The old bridge used a 3 s read timeout, then flushed the port before the next command [L2]. A late `:` would be thrown away, or with a different flush order it would be read as the answer to the next query. Wait for this colon with a long timeout, or treat a timeout as "unknown" and resync with `\r` before continuing. Whether the 5030UB actually holds the colon this long is **UNVERIFIED**. The old bridge observed `PWR=02` 3 s after `PWR ON` [observed L1], which suggests the colon comes quickly on this model. |
| `PWR ON` during cool-down | Returns `ERR` [observed]. Wait for `PWR=00`, then send it. |
| `PWR OFF` during warm-up | Deferred or ignored until the projector "starts completely" (E1). Re-check `PWR?` after warm-up. |
| `SOURCE`/`SOURCE?` in standby | `ERR` [observed; E1 state table]. Only query the source when `PWR=01` (or `02`). |
| `MUTE` is picture blank, not audio | There is no audio path on this model. |
| `VOL`, `FREEZE` | Not supported on this model; they return `ERR`. |
| Lower-case hex | The old impl sends `SOURCE a0` (`{:02x}`) [L2]. Epson only shows upper case. Whether lower case is accepted is **UNVERIFIED**. Send upper case. |
| Unknown SOURCE sub-codes | The old decoder errored on any code outside 10/20/21/30/31/40/41/A0 [L2]. `SOURCE?` may report `A1`, `34`, `D0`, etc. (§7.2). Decode by high nibble. |
| `ERR` vs `ERR=xx` | Same prefix, different meaning (§3.4). |
| Status collapse | Do not collapse `02` and `03` into on/off when deciding whether a command is allowed (L1 makes the same point). |
| Lamp re-strike | A failed strike adds 30 s per retry (40/70/100 s). After the third failure: `PWR=05` (or no reply), then `ERR?` gives `03`. |
| Abnormal state | No reply at all, not `ERR`. Don't mark the serial link dead after one timeout. |
| `SPEED`, `INITALL` | Never send them from automation. |

---

## 9. Old implementation vs sources

| Topic | Old implementation (L2) / old doc (L1) | Sources | Verdict |
|---|---|---|---|
| Terminator | `\r\n` | Epson: `\r` (E1); HA lib `\r`; openHAB `\r\n` | Both work. Prefer `\r`. |
| Reply framing | Split on `\r`, strip leading `:` | `<value>\r:`, prompt *after* the CR (E1, E2) | Same bytes. L1 describes the `:` as "preceding the next reply", which is a consequence of splitting on `\r`. Framing on `:` is cleaner. |
| Wake | Sends `\r\n` on open; L1 says "the serial receiver is asleep" | Epson: null command `\r` → `:`, no sleep concept | Harmless. The "asleep" claim is unsupported. |
| PWR codes | 00, 01, 02, 03, 05, 07 | TW9200 sheet: exactly 00, 01, 02, 03, 05, 07 | **Matches.** Also decode 04 and 09 defensively. |
| SOURCE codes | 10, 20, 21, 30, 31, 40, 41, A0 with names like `input2DSub15`, `input3DigitalRgb` | TW9200 sheet adds 14, 15, 1F, 33-35, A1, A3-A5, D0-D5, F0-F2. Names: 10 = Component, 20/21 = PC, 30 = HDMI1, 31 = HDMI1 Digital-RGB, 41 = Video. | Old set is a correct subset, but its names come from the 2005 TW100-era table. The missing sub-codes would make `SOURCE?` fail if the projector reports them. |
| Source set encoding | Lower-case hex (`SOURCE a0`) | Upper case in all Epson material | Use upper case. |
| Read timeout | 3 s for every command, including `PWR ON` | `PWR ON` colon up to 40-100 s; `SOURCE` 5 s; others 3 s | Too short for `PWR ON` and borderline for `SOURCE`. |
| Flush before each command | Yes | E1: wait for the colon instead | Flushing is fine as a resync step, but not as a substitute for waiting for the previous colon. |
| Verify loop | Read state → set → sleep → re-read, ×3 | Not specified by Epson; openHAB/HA are similar but without retries | Reasonable. Keep it, with per-command timeouts. |

---

## 10. Recommended firmware behaviour

Derived from E1/E4 timing, openHAB/HA practice, and observations on this projector. Values marked
(tunable) should be config constants.

**Transport and queue**

- One command at a time through a single FIFO. Never write while a reply is pending.
- Terminate with `\r` only. Encode hex parameters in upper case.
- Reply is complete on `:`. Decode per §3.4.
- Leave at least about 100 ms between the `:` and the next command (tunable; not required by Epson,
  but cheap insurance).

**Timeouts (wait for `:`)**

| Command | Timeout | On timeout |
|---|---|---|
| `\r` (null / resync) | 1 s | Link down. Retry with backoff. |
| Queries (`PWR?`, `SOURCE?`, `LAMP?`, `ERR?`, ...) | 3 s (E1 "all others") | Send `\r`, wait for `:`, retry once. If still nothing: mark the projector unavailable in HA. |
| Most sets | 3 s | Same as above. Then re-query to confirm. |
| `SOURCE xx` | 10 s (5 s spec plus margin for unstable sync) | Re-query `SOURCE?`. |
| `PWR ON` | 100 s (third-strike worst case, E4) | Not fatal. Resync with `\r` and poll `PWR?`. |
| `PWR OFF` | 10 s | Not fatal. Poll `PWR?`. |

**Polling cadence**

| State (last `PWR=`) | Poll | Extra queries |
|---|---|---|
| `00` standby | `PWR?` every 10 s (HA and openHAB both default to about 10 s) | `LAMP?` every 5-10 min (openHAB caches lamp hours for 5 min). `SNO?` once at startup. |
| `02` warm-up / `03` cool-down | `PWR?` every 2-3 s until it changes | none |
| `01` on | `PWR?` every 10 s | `SOURCE?`, `MUTE?`, `CMODE?`, `LUMINANCE?` every 10-30 s. `LAMP?` every 5-10 min. |
| `05` abnormal | `PWR?` every 10 s | `ERR?` once per entry to `05`, published as a problem/diagnostic entity |
| No reply | `\r` every 10 s, exponential backoff to 60 s | Publish HA `availability=offline` |

- After any command, re-query the affected property immediately rather than waiting for the next
  poll.
- Skip a scheduled poll if a command is queued or in flight (L1).

**Power sequencing**

- `turn_on`:
  - `PWR?` returns `03`: wait, polling every 2-3 s, until `00` (cap at 180 s, tunable). Then send `PWR ON`.
  - `PWR?` returns `00` or `05`: send `PWR ON` and wait for `:` (100 s).
  - Then poll until `01`.
  - Do not send `SOURCE` until `PWR=01`. Epson allows it during warm-up, but `01` is safer.
- `turn_off`:
  - `PWR?` returns `01`: send `PWR OFF`.
  - `PWR?` returns `02`: wait for `01` first (E1: PWR OFF is executed only after a complete start).
  - Then poll until `00`.
  - After the `:`, hold other non-`PWR?` commands for 10 s (openHAB/HA practice).
- Retry a refused (`ERR`) power or source set at most 3 times, 3-5 s apart, re-reading state each time
  (same policy as the old bridge). Then report failure over MQTT.

**HA entities: minimum set**

| Entity | Command(s) | Notes |
|---|---|---|
| Power switch / media_player state | `PWR?`, `PWR ON`, `PWR OFF` | Publish the raw six-state status too (00/01/02/03/05/07) |
| Source select | `SOURCE?`, `SOURCE 30/A0/10/20/41` | Map reported sub-codes by high nibble |
| Lamp hours sensor | `LAMP?` | Decimal |
| Error / problem sensor | `PWR=05` plus `ERR?` | `ERR?` support UNVERIFIED on this model |
| Picture blank switch | `MUTE?`, `MUTE ON/OFF` | Only when `PWR=01` |
| Lamp mode select | `LUMINANCE?`, `LUMINANCE 00/01` | Normal / ECO |
| Color mode select | `CMODE?`, `CMODE xx` | §7.3 |
| Serial number (device info) | `SNO?` | Once at startup; works in standby |
