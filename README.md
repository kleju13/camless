<img src="gui/icon.svg" width="120" height="120" alt="">

# camless

[![Latest release](https://img.shields.io/github/v/release/kleju13/camless?style=for-the-badge&labelColor=0b0b0b&color=262626&logo=github&logoColor=f2efe9)](https://github.com/kleju13/camless/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/kleju13/camless/ci.yml?branch=main&label=CI&style=for-the-badge&labelColor=0b0b0b)](https://github.com/kleju13/camless/actions/workflows/ci.yml)
[![License](https://img.shields.io/github/license/kleju13/camless?style=for-the-badge&labelColor=0b0b0b&color=262626)](LICENSE)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-Support-16a34a?style=for-the-badge&labelColor=0b0b0b&logo=ko-fi&logoColor=4ade80)](https://ko-fi.com/kleju13)

A lightweight replacement for NZXT CAM. It controls fan and pump curves, lighting and the Kraken LCD in two native binaries (about 6 MB total, compared to CAM's ~500 MB Electron install).

**[Project page](https://kleju.dev/camless.html?lang=en)**: background on camless and KrakenDial, plus CPU usage benchmarks against CAM.

![The Cooling page: liquid, CPU and GPU temperatures, and each fan on its curve](docs/screenshots/cooling.png)

**[Download camless-setup.exe](https://github.com/kleju13/camless/releases/latest/download/camless-setup.exe)** · Windows 10 and 11 (x64) · [Linux](#linux) (x64)

## What it does

- **Flexible fan curves.** Graph, fixed duty, mix (max, min, average, sum) or trigger curves on CPU, GPU or liquid temperature, load or power. Supports hysteresis, separate rise and fall response times, plus per-fan offsets and limits.
- **On-device Kraken curves.** Curves a Kraken can run on its own are stored on the cooler, so your pump keeps running safely if camless stops.
- **Lighting.** CAM's lighting effects on the Kraken ring, Control Hub and supported NZXT RGB controllers.
- **Kraken LCD.** Show liquid temperature, stream frames from your own program over the local API, or render a CAM web page such as [KrakenDial](https://github.com/kleju13/krakendial).
- **Sensor history.** Tracks temperatures, loads, power and fan speeds from the last 10 minutes up to 30 days with zoomable charts.
- **Games and FPS (experimental).** Opt-in session tracker with Steam, Epic and Xbox detection, ETW frame rate and 1% low capture on Windows, local Steam library covers and warm-up/cool-down charts.
- **MCP server for AI assistants.** `camless mcp` lets MCP clients read sensors and update fan curves under strict safety bounds.
- **Profiles and CAM import.** Switch full setups or pull your current curves, nicknames, lighting and LCD mode directly from NZXT CAM.
- **Tray app with auto-updates.** Checks GitHub releases for updates. Closing the window leaves fan control running in the background.

| Monitoring | Kraken curves |
|---|---|
| ![CPU, GPU and liquid temperatures with their charts over ten minutes, and load, power, fan and frame rate charts](docs/screenshots/monitoring.png) | ![Editing a fan curve that follows the GPU, with the current temperature marked](docs/screenshots/curves.png) |
| **Lighting** | **LCD** |
| ![The Tai Chi effect on Control Hub fans](docs/screenshots/lighting.png) | ![The Kraken LCD showing a web page](docs/screenshots/lcd.png) |

> [!WARNING]
> camless controls your pump and fan speeds, and a bad curve can overheat your hardware. It comes with no warranty (sections 15 and 16 of the [license](LICENSE)). Two safeguards always apply regardless of config. While camless runs, liquid at 55 °C or above forces every managed fan and pump to 100%. Every curve stored on a Kraken also ramps to 100% at 55 °C liquid even if camless is not running. See [Fan control](docs/how-it-works.md#fan-control) for details.

camless is not affiliated with or endorsed by NZXT. NZXT, CAM and Kraken are trademarks of NZXT, Inc.

## Supported devices

These devices have been tested on real hardware ([hardware/verified.toml](hardware/verified.toml)):

| Device | USB ID | Verified | Tested by |
|---|---|---|---|
| Kraken Elite 2024 (Kraken Elite V2) | `1e71:3012` | pump, fans, lighting, LCD | [@kleju13](https://github.com/kleju13) |
| Control Hub (H9 Flow RGB+) | `1e71:2022` | fans, lighting | [@kleju13](https://github.com/kleju13) |
| Kraken 2023 (Kraken Base) | `1e71:300e` | pump, fans, LCD (fw 2.0.0) | [@dominixik](https://github.com/dominixik), [@Gold13821](https://github.com/Gold13821) |
| Kraken Elite 2023 | `1e71:300c` | pump, fans, LCD (fw 2.1.0) | [@djinn2526](https://github.com/djinn2526) |
| Kraken Z3 (Z53, Z63, Z73) | `1e71:3008` | pump, fans, RGB header, built-in LCD, web page on Windows (experimental) (fw 5.11.0) | [@johngagefaulkner](https://github.com/johngagefaulkner), [@jacobmoses10](https://github.com/jacobmoses10) |
| RGB & Fan Controller (3+6 ch) | `1e71:2011` | lighting (fw 1.7.0) | [@koshyn1992-stack](https://github.com/koshyn1992-stack) |
| RGB & Fan Controller (3+6 ch) | `1e71:2019` | fans, lighting (fw 1.7.0) | [@ssx13337-ux](https://github.com/ssx13337-ux) |
| RGB & Fan Controller (3+6 ch) | `1e71:2020` | fans, lighting (fw 1.7.0) | Reddit user, [@Gold13821](https://github.com/Gold13821) |
| RGB Controller (H5 Flow) | `1e71:2012` | F140 and F120 lighting (fw 1.5.0) | [@jacobmoses10](https://github.com/jacobmoses10) |
| RGB Controller (2023) | `1e71:2021` | lighting (fw 1.5.0) | Reddit user |
| RGB & Fan Controller | `1e71:2010` | fans, lighting (fw 1.13.0, Linux) | [@megafof](https://github.com/megafof) |
| Smart Device V2 (H510 Elite) | `1e71:200f` | lighting (fw 1.13.0) | [@huHUder-de](https://github.com/huHUder-de) |
| HUE 2 Ambient | `1e71:2002` | lighting (fw 2.6.0, no ambient mode) | [@Gold13821](https://github.com/Gold13821) |
| NZXT Motherboard (N7 Z790) | `1e71:201d` | lighting, 4 RGB headers (fw 1.1.0) | [@Izzlidat](https://github.com/Izzlidat) |
| NZXT N7 Z390 (USB controller) | `1e71:2005` | fans, lighting (fw 1.6.0) | [@PhageOS](https://github.com/PhageOS) |
| Kraken X2 (X42, X52, X62, X72) | `1e71:170e` | pump, fans, lighting (fw 6.2); lighting (fw 2.1.8) | [@PhageOS](https://github.com/PhageOS), [@Pav-Osmolski](https://github.com/Pav-Osmolski) |
| Kraken X3 (X53, X63, X73) | `1e71:2014` | pump, lighting (fw 2.1.0) | [@Abstinence6](https://github.com/Abstinence6) |
| Asiahorse Umbra V2 | `1a86:fe04` | fans, lighting (fw 1.2.1, Linux) | [@Unitas81](https://github.com/Unitas81) |

camless also includes unverified and experimental drivers for older Krakens (M22, Asetek X31/X41/X61), Kraken Plus 2024, Smart Device V1/V2, Grid+ V3, HUE 2, third-party hubs (Lian Li, Corsair, HYTE, Nollie, iBUYPOWER), Linux motherboard fan headers and GPU fans. See the **[full device list](docs/devices.md)** for every USB ID and caveat.

If the app marks your hardware as *Unverified* or *Experimental*, use *It works* or *Something is wrong* in the sidebar to file a pre-filled report. For unsupported NZXT devices, use *Settings → Devices → Create report*, or see [CONTRIBUTING.md](CONTRIBUTING.md) to add a driver.

## Install

### Windows

1. Quit NZXT CAM and disable it in *Task Manager → Startup apps*. CAM opens devices exclusively while running (CAM Service can stay on).
2. Run [camless-setup.exe](https://github.com/kleju13/camless/releases/latest/download/camless-setup.exe). It installs to `C:\Program Files\camless`. Because the binary is not code-signed, SmartScreen may prompt you (*More info → Run anyway*). You can also install via PowerShell with SHA-256 verification:
   ```powershell
   irm https://raw.githubusercontent.com/kleju13/camless/main/scripts/install.ps1 | iex
   ```
3. Launch camless from the Start menu and accept the administrator prompt so the service can read CPU temperatures. To skip future UAC prompts, enable *Settings → Service → Start as administrator without asking*.
4. Optional: pull in your existing CAM setup with *Profiles → Import from NZXT CAM*.

Updates are checked at startup and installed from the sidebar or *Settings → About*. Uninstall from Windows *Settings → Apps* (keeps `%APPDATA%\camless` unless you choose to remove it).

**CPU temperature on Windows** requires [PawnIO](https://pawnio.eu) and its signed module (`IntelMSR.bin` or `AMDFamily17.bin` from [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules/releases/latest)) placed in `C:\Program Files\camless`. The app tells you which file your CPU needs. Kraken liquid temperature works out of the box without PawnIO, so new curves default to it. See [CPU and GPU sensors](docs/how-it-works.md#cpu-and-gpu-sensors) for details.

### Linux

Requires x64, glibc 2.34+, WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`), GTK 3 and `curl`. Tray icons require `libayatana-appindicator3-1` (or `libappindicator3-1`) and a desktop with StatusNotifier support (KDE Plasma, or GNOME with the AppIndicator extension).

1. Download `camless-linux-x86_64.tar.gz` and its `.sha256` from [releases](https://github.com/kleju13/camless/releases), verify and install:
   ```bash
   sha256sum -c camless-linux-x86_64.tar.gz.sha256
   tar -xzf camless-linux-x86_64.tar.gz
   ./camless/install.sh
   ```
2. `install.sh` puts `camless` and `camless-gui` in `~/.local/bin`, registers a systemd user service and installs udev rules (`/etc/udev/rules.d/71-camless.rules` and `72-camless-fans.rules`) via `sudo`. Replug devices or reboot if camless cannot open them right away.
3. To uninstall, run `~/.local/share/camless/uninstall.sh`. Your config stays in `~/.config/camless`.

Linux runs the same drivers via hidraw and usbfs without root. Differences from Windows: CPU temperatures come from hwmon (no PawnIO needed), *Import from NZXT CAM* and ETW frame rates are Windows-only, and you should avoid running another fan controller (such as CoolerControl or `fancontrol`) on the same channels. See [Linux](docs/how-it-works.md#linux) for full details.

## Documentation

- [Supported devices](docs/devices.md): verified, unverified, experimental and third-party hardware.
- [Configuration](docs/config.md): `camless.toml`, profiles, curve types and CLI commands.
- [How it works](docs/how-it-works.md): architecture, fan safeguards, sensors, history, games, MCP, LCD web mode, local API and Linux.
- [Protocol notes](docs/protocol.md): USB/HID wire protocols per device and what did not work.
- [Contributing](CONTRIBUTING.md): codebase layout, adding a driver, capturing CAM and building from source.

## Not done yet

- NZXT H1 V2, HUE 2 Motherboard and lighting on one 3+6 channel RGB & Fan Controller (`201f`).
- Frame rate capture on Linux.
- Lian Li wireless controllers, multi-effect lighting on third-party hubs and hardware verification of experimental drivers.

## Credits

Device protocol knowledge comes primarily from [liquidctl](https://github.com/liquidctl/liquidctl), the Linux `nzxt-kraken3` and `nzxt-smart2` drivers, and [Nexus](https://github.com/hello-nexus/nexus). Kraken LCD frames use [Q565](https://github.com/seritools/q565) by seritools, with the Kraken Elite streaming protocol captured directly from CAM. Sensor history, game sessions, ETW frame counting and the MCP server were inspired by Nexus. Full per-device credits live in [Protocol notes](docs/protocol.md).

## Support

camless is free and open source under AGPL-3.0, with no paywalls or locked features. If it's useful to you and you want to support ongoing development, you can leave a one-time tip on Ko-fi:

[![Support me on Ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/kleju13)

## License

Copyright (C) 2026 kleju13 and camless contributors.

Licensed under [GNU AGPL v3](LICENSE). You may use, modify and share it freely, including at work. If you distribute a modified version or run it for others over a network, you must publish the source under the same license.

The Archivo, Saira and Hanken Grotesk fonts in `gui/ui` are under the [SIL Open Font License](gui/ui/OFL.txt).
