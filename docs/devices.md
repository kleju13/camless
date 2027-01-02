# Supported devices

camless tracks hardware verification in [hardware/verified.toml](../hardware/verified.toml). Any supported device not listed there is shown in the app as *Unverified* or *Experimental*, with one-click buttons to submit an *It works* or *Something is wrong* GitHub issue.

## Verified NZXT devices

Tested on real hardware by the maintainer or community members:

| Device | USB ID | Verified | Tested by |
|---|---|---|---|
| Kraken Elite 2024 (Kraken Elite V2) | `1e71:3012` | pump and fan curves, lighting, LCD | [@kleju13](https://github.com/kleju13) |
| Control Hub (H9 Flow RGB+) | `1e71:2022` | fan duties, lighting | [@kleju13](https://github.com/kleju13) |
| Kraken 2023 (Kraken Base) | `1e71:300e` | pump and fan curves, LCD (fw 2.0.0) | [@dominixik](https://github.com/dominixik), [@Gold13821](https://github.com/Gold13821) |
| Kraken Elite 2023 | `1e71:300c` | pump and fan curves, LCD (fw 2.1.0) | [@djinn2526](https://github.com/djinn2526) |
| Kraken Z3 (Z53, Z63, Z73) | `1e71:3008` | pump and fan curves, RGB header, built-in LCD, [web page on Windows](how-it-works.md#kraken-z3-pages-on-windows) (experimental) (fw 5.11.0) | [@johngagefaulkner](https://github.com/johngagefaulkner), [@jacobmoses10](https://github.com/jacobmoses10) |
| RGB & Fan Controller (3+6 ch) | `1e71:2019` | fan duties, lighting (fw 1.7.0) | [@ssx13337-ux](https://github.com/ssx13337-ux) |
| RGB & Fan Controller (3+6 ch) | `1e71:2020` | fan duties, lighting (fw 1.7.0) | Reddit user, [@Gold13821](https://github.com/Gold13821) |
| RGB Controller (H5 Flow) | `1e71:2012` | F140 and F120 lighting (fw 1.5.0) | [@jacobmoses10](https://github.com/jacobmoses10) |
| RGB Controller (2023) | `1e71:2021` | lighting (fw 1.5.0) | Reddit user |
| RGB & Fan Controller | `1e71:2010` | fan duties, lighting (fw 1.13.0, two in one PC, Linux) | [@megafof](https://github.com/megafof) |
| Smart Device V2 (H510 Elite) | `1e71:200f` | lighting with case LED strip (fw 1.13.0) | [@huHUder-de](https://github.com/huHUder-de) |
| HUE 2 Ambient | `1e71:2002` | lighting (fw 2.6.0; ambient mode not implemented) | [@Gold13821](https://github.com/Gold13821) |
| NZXT Motherboard (N7 Z790) | `1e71:201d` | lighting on its 4 NZXT RGB headers (fw 1.1.0; the fan headers are on the board's Super I/O chip, not this controller) | [@Izzlidat](https://github.com/Izzlidat) |
| NZXT N7 Z390 (USB controller) | `1e71:2005` | fan duties on `SYS_FAN1` to `6`, lighting (fw 1.6.0) | [@PhageOS](https://github.com/PhageOS) |
| Kraken X2 (X42, X52, X62, X72) | `1e71:170e` | pump and fan presets, pump ring, logo (fw 6.2); readings, pump ring, logo (X62, fw 2.1.8) | [@PhageOS](https://github.com/PhageOS), [@Pav-Osmolski](https://github.com/Pav-Osmolski) |

## Unverified NZXT devices

Implemented from liquidctl, Linux kernel drivers and Nexus, but not yet reported running with camless:

| Device | USB ID | What camless drives |
|---|---|---|
| Kraken Plus 2024 | `1e71:3014` | pump and fan curves, reported lighting channels, LCD at reported dimensions |
| Kraken X3 (X53, X63, X73) | `1e71:2007`, `1e71:2014` | pump curve, pump ring, logo, RGB header |

## Experimental NZXT devices

Implemented from liquidctl, Linux drivers or hardware reports alone, without Nexus cross-reference or real-hardware runs in camless. The app marks them *Experimental*:

| Device | USB ID | What camless drives |
|---|---|---|
| Kraken M22 | `1e71:1715` | pump ring, logo |
| Kraken X31, X41, X61 (and X40, X60) | `2433:b200` | pump and fan duties, logo (Windows needs WinUSB bound with [Zadig](https://zadig.akeo.ie)) |
| Smart Device V1 (H200i, H400i, H500i, H700i) | `1e71:1714` | 3 fan ports, 1 LED channel |
| Grid+ V3 | `1e71:1711` | 6 fan ports |
| Smart Device V2 (H510 Elite, H510i, H710i, H210i) | `1e71:2006`, `1e71:200d` | 3 fan ports, 2 LED channels |
| RGB & Fan Controller | `1e71:2009`, `1e71:200e` | 3 fan ports, 2 LED channels |
| RGB & Fan Controller (3+6 ch) | `1e71:2011`, `1e71:201f` | 3 fan ports (lighting disabled, protocol changed; see [Protocol notes](protocol.md)) |
| HUE 2 | `1e71:2001` | 4 LED channels |

## Other brands (experimental)

Off by default. Enable under *Settings → Devices → Other brands* or `[devices] other_brands = true` in `camless.toml`.

None of these hubs have been verified with camless on real hardware yet. Lighting is limited to off or a single static color per channel. camless never opens keyboards or mice, and steps back while the vendor's own app is running (see [Other brands](how-it-works.md#other-brands)).

| Device | USB ID | What camless drives |
|---|---|---|
| Lian Li Uni Hub (SL, AL, SL-Infinity, SL v2, AL v2) | `0cf2:7750`, `0cf2:a100` to `a106` | 4 fan ports, per-port lighting |
| Lian Li Uni Fan TL controller | `0416:7372` | per-fan duties and speeds, per-port lighting |
| Lian Li Galahad II (Trinity, Trinity Performance, LCD) | `0416:7373`, `0416:7371`, `0416:7395` | radiator fans and pump, liquid temperature on LCD model |
| Lian Li Strimer Plus V2 | `0cf2:a200` | 24-pin and 8-pin cable lighting |
| Asiahorse Umbra V2 | `1a86:fe04` | shared fan duty, single color across 10 ARGB ports |
| Nollie ARGB controllers (1 to 32 ch) | 16 models under `3061`, `16d2`, `16d5` ([full list](protocol.md#nollie-argb-controllers)) | per-channel lighting |
| Corsair iCUE LINK System Hub | `1b1c:0c3f` | LINK fans and pumps, temperature probes, per-device lighting |
| Corsair Commander Pro, Obsidian 1000D | `1b1c:0c10`, `1b1c:1d00` | 6 fan ports, 4 temperature probes (Linux requires unloading `corsair-cpro`) |
| HYTE Smart Hub | `3402:0904` | 4 fan headers, 4 ARGB ports |
| HYTE Nexus Portal NP50 | `3402:0901` | FP12 fans, 4-pin header, module and logo lighting |
| iBUYPOWER MiniHub | `3402:0900` | 2 fan ports, 4 ARGB ports |

## ASUS Aura lighting (experimental)

Only the **ASUS TUF GAMING B550M-PLUS** layout is supported. Start the local OpenRGB SDK server on port 6742, select **Direct** for the board in OpenRGB and turn on **Settings → Devices → ASUS Aura** in camless. This setting is independent of motherboard fan control. Avoid running another effect on the same LEDs.

Under **Lighting → ASUS Aura**, choose one effect for the three onboard LEDs or set either 12 V RGB header separately. Each analog header displays one color at a time. **ARGB Header 1** supports per-LED animation. Enter the actual chain length and press **Apply** or **Enter**. The software limit of 500 LEDs is subject to the controller's limit and the available power.

- **0 LEDs** keeps the ARGB controls visible and pauses output to the strip. Use **Off** before setting zero if you want the strip dark.
- **Don't change** stops updates to a channel and can leave its last color visible.
- To configure this in TOML, set `asus_argb = 0` under `[devices]` and adjust the count as needed. Omit the key to disable the connection.

Only the onboard LEDs have been visually confirmed. See the [OpenRGB protocol notes](protocol.md#asus-aura-through-openrgb).

## Motherboard and GPU fans (experimental)

Both are off by default and have not yet been verified on real hardware:

- **Motherboard fans** (*Settings → Devices → Motherboard fans*): on Linux, drives Super I/O fan headers (`nct6775`, `it87`, `f71882fg`, `w83627ehf`) through hwmon. On Windows, with PawnIO's `LpcIO.bin` next to `camless.exe`, reads the headers' speeds and, on Nuvoton NCT6779D and NCT679xD chips, sets the headers that a scan in Settings saw a fan follow; ITE chips are read only. The BIOS keeps any unassigned header and regains control when camless stops.
- **GPU fans** (*Settings → Devices → GPU fans*): controls NVIDIA card fans on Windows via NVML (requires administrator rights), AMD cards on Windows that offer direct percentage control via ADL2 Overdrive5, and AMD card fans on Linux via `amdgpu` hwmon. Unassigned fans stay on the card's own curve; on Windows, 0% returns control to the card, which decides whether the fans stop.

See [Motherboard fans](how-it-works.md#motherboard-fans) and [GPU fans](how-it-works.md#gpu-fans) for hand-back and conflict details.

## Adding or reporting hardware

Unsupported NZXT devices show up in the app as "no driver yet". Use *Settings → Devices → Create report* (or run `camless report`) to generate a GitHub hardware report with USB interfaces, endpoints and HID report IDs. Drivers are single Rust files; see [CONTRIBUTING.md](../CONTRIBUTING.md) to write one.
