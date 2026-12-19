# Contributing

The maintainer only owns a Kraken Elite 2024 and a Control Hub. Support for every other device relies on people who own the hardware. Each driver is a single Rust file, and the service, config and UI pick up new models automatically from what the driver describes.

If you own an unsupported device and do not want to write a driver yourself, open a [hardware report](https://github.com/kleju13/camless/issues/new?template=hardware-report.yml). Run `camless report` to collect the USB interfaces, endpoints and HID report IDs (it only reads standard USB descriptors). Without camless, the device name plus Device Manager Hardware IDs (Windows) or `lsusb` output (Linux) is enough to start.

This project is licensed under [GNU AGPL v3](LICENSE). By opening a pull request you agree that your contribution is licensed under the same terms.

## Layout

| Path | Purpose |
|---|---|
| `src/` | `camless` crate: service, drivers and CLI |
| `src/drivers/<model>.rs` | single device driver and protocol implementation |
| `src/drivers/mod.rs` | `Driver` and `Lcd` traits, `MODELS`, bus scanning |
| `src/drivers/hid.rs`, `hue2.rs` | shared HID I/O and Hue 2 lighting protocol |
| `src/drivers/usb.rs`, `serial.rs`, `winhid.rs`, `hidraw.rs`, `vendor.rs` | USB bulk transfers (WinUSB/usbfs), serial ports, Windows HID helpers, Linux hidraw helpers, vendor app detection |
| `src/daemon.rs` | service loop: curves, duties, reloads, failsafes |
| `src/web.rs`, `src/cdp.rs` | headless Chromium LCD rendering over DevTools pipes |
| `src/backdrop.rs` | baked background loop playback behind LCD web pages |
| `src/history.rs` | sensor and fan history (1 h in RAM, 30 d CSV on disk) |
| `src/games.rs`, `src/games/linux.rs`, `src/fps.rs` | game session tracking and Windows ETW frame rates |
| `src/mcp.rs` | `camless mcp` stdio server |
| `core/` | config, profiles, curve engine, CAM import, status types (no hardware code) |
| `gui/` | tray icon, WebView2 (`app.rs`) / GTK+WebKitGTK (`app_gtk.rs`), local JSON API and updater |
| `gui/ui/` | frontend HTML, CSS and vanilla JS embedded into `camless-gui` (add new files to `gui/src/assets.rs`) |
| `installer/camless.iss` | Inno Setup script for `camless-setup.exe` |
| `linux/` | udev rules, systemd user unit, desktop entry, `install.sh` and `uninstall.sh` |
| `scripts/` | `package.ps1`, `install.ps1`, `package-linux.sh` |
| `.github/workflows/` | `ci.yml` (PR builds/tests) and `release.yml` (`v*` tag releases) |
| `tools/capture/` | Frida scripts for logging NZXT CAM USB/HID traffic |
| `tools/icon/` | generates `gui/camless.ico` and `gui/icon.svg` |
| `docs/protocol.md` | wire protocol notes per device |

## Adding a device

1. **Research the protocol.** Start with [liquidctl](https://github.com/liquidctl/liquidctl) and the Linux kernel drivers. If the device is not documented there, capture CAM traffic (see [Capturing CAM](#capturing-cam)).
2. **Implement `src/drivers/<model>.rs`.** Use `control_hub.rs` (fans and lighting) or `kraken_elite_v2.rs` (pump, stored curves, LCD) as a reference:
   - Define `pub const MODEL: Model` using the matching constructor:
     - `Model::hid(vid, pid, slug, name, open)` for standard NZXT HID devices (set `interface` if multiple HID interfaces exist).
     - `Model::usb(...)` for non-HID USB devices (WinUSB on Windows, usbfs on Linux).
     - `Model::vendor_hid(..., vendor, usage, open)` for third-party hubs, using `Usage::Exact` or `Usage::Vendor` so keyboards and mice never match (see `lianli.rs`, `umbra.rs`).
     - `Model::vendor_serial(...)` for third-party USB serial hubs (see `hyte.rs`).
     - Set `experimental: true` when the driver has no real-hardware run in camless and relies on a single upstream source or experimental upstream support (all third-party hubs are experimental by default).
   - Implement `describe()` (fan channels with `pump`, `min_duty`, `device_curves`; light channels with LED counts and supported `modes`; LCD), `sensors()`, `poll()`, `set_duties()`, `set_lighting()`, and `store_curve()` / `lcd()` where supported.
   - Keep report builders and parsers as pure functions with unit tests against captured bytes.
3. **Register the model.** Add it to `MODELS` in `src/drivers/mod.rs` and add its USB ID to `linux/71-camless.rules` (using a `tty` rule for serial hubs). A unit test verifies that both lists match.
4. **Test on hardware.** Run `camless status` to verify channels and readings, then test with `camless run --verbose` and a small config.
5. **Mark verified hardware.** Add the device to `hardware/verified.toml` only for features you actually ran on real hardware, citing the issue or PR. `describe()` reads `verified` and `experimental` from `MODEL.verified()` and `MODEL.is_experimental()`; do not hardcode them.
6. **Document the protocol.** Add a section to `docs/protocol.md` covering commands, sources and anything that did not work.

### Driver rules

- **Never write flash.** No firmware updates and no saving images or settings to flash/EEPROM. Flash uploads have bricked 2023/2024 Kraken Elites into bootloader mode (liquidctl #774, #907, #927). Use streaming and runtime commands only.
- **Fail safe.** Any curve stored on a device must still ramp up when hot. Kraken drivers enforce a floor from 45 °C to 55 °C liquid (100% at 55 °C).
- **Rate-limit Hue 2 lighting.** Hue 2 devices drop packets sent faster than ~4 per 0.5 s. Use `hue2::write` or `hue2::send`.
- **Keep dependencies minimal.** Do not add crates without a solid reason.

## Capturing CAM

### Test the Kraken Z3 display

For the new page controls, see [Kraken Z3 pages in the Windows beta](docs/how-it-works.md#kraken-z3-pages-in-the-windows-beta). The separate beta.6 check below shows an image already on the cooler. The [Z53 owner confirmed that check](https://github.com/kleju13/camless/issues/62#issuecomment-7865453678) on firmware 5.11.0. It needs no new CAM recording or power cycle.

1. Keep the PC idle. Quit NZXT CAM from its tray icon and close other cooler control apps. Leave the camless service running with the local API enabled. Check the liquid temperature and pump speed. Run the camless window as a regular user.
2. Choose **Settings → Devices → Test LCD**. An old image could contain private information or outdated readings. If that's OK, choose **Start test** and watch the Kraken. Expect a still image for about five seconds, then the built-in liquid temperature. The service continues to run the cooling curves.
3. Check the pump, fans and LCD. Use **Copy result**, review the text and share it with what you saw. No photo or ZIP needed. If liquid temperature did not come back, stop testing and check the service and cooling. If the Kraken is your only supported LCD and cooling is normal, keep the PC idle and CAM closed. Stop the service, run `.\camless.exe lcd liquid` in PowerShell from the installation folder, then start the service again and check the LCD and fan speeds.

If there is **no other matching frame**, keep the PC idle and choose **Settings → Service → Stop** before opening CAM. This pauses software curves. Show KrakenDial in CAM for 30 seconds, quit CAM from the tray, then start the camless service again. Check cooling before trying **Test LCD** once more.

The test checks whether the service can open USB interface 0, then releases it without sending any image data. It separately checks display selection over HID. It does not read the image itself, create or delete slots, change the splash screen or upload results. A successful response still needs a visual check.

### Check Kraken Z3 LCD memory

The [Z53 memory check in #62](https://github.com/kleju13/camless/issues/62#issuecomment-7839818384) is complete. See [the display test](#test-the-kraken-z3-display) for the next steps.

To check memory separately, use **Settings → Devices → Check LCD memory** with one Kraken Z3 on firmware 5.11.0 in the Windows beta. Keep the local API enabled and run the window as a regular user. The check reads the table of 16 image slots without sending images or changing slots. It runs in the service, with no recorder download.

1. Disable automatic startup for NZXT CAM. Keep the PC idle and close other fan control apps. If camless is running, choose **Settings → Service → Stop** before opening CAM. This pauses software curves. Show KrakenDial in CAM for 30 seconds. Quit CAM from the tray, start the camless service again and check the fan speeds.
2. Click **Check LCD memory → Save first reading**. If you see an error, choose **Copy error**, review the text and share it in the issue. Stop here. If you get a ZIP right away, all slots were empty. Skip to step 4. Only power off if the app says **First reading saved**.
3. Shut down Windows, switch the power supply off for 60 seconds, then power up without starting CAM. Open camless and choose **Settings → Devices → Compare LCD memory**. Confirm only after a full power cut. If CAM started in between, use **Discard** and start over.
4. Choose **Open config folder**. Review `lcd-memory.json` in `kraken-z3-memory-*.zip` before sharing the ZIP. It contains firmware, memory sizes, slot metadata and a comparison when available. It contains no pictures or device hash. The local `kraken-z3-before.json` includes the hash and is removed after comparison or discard. Nothing is uploaded.

The [protocol notes](docs/protocol.md#z3-firmware-and-the-read-only-memory-check) explain why this check cannot establish whether the cooler writes to flash.

### Kraken Z3 display in the Windows beta

Beta 0.6.3-beta.5 adds the cooler's replies to the [Z53 recording](docs/protocol.md#z53-web-display) for [#62](https://github.com/kleju13/camless/issues/62). No LCD memory check or power cycle is needed. Use one connected Z53, Z63 or Z73, the Windows desktop beta with the local API enabled and NZXT CAM in its default Program Files folder. Run both windows as a regular user.

1. Quit CAM from the tray. Leave the PC idle and close other fan control apps.
2. In camless, open **Settings → Devices → Capture NZXT CAM**. Review the prompt and choose **Download and record**. The app downloads temporary Python and Frida runtimes (about 75 MB), verifies both SHA-256 hashes and prepares the recorder before stopping the service. Software curves pause. CAM can change cooling and lighting.
3. When CAM opens, show KrakenDial or another updating web page on the LCD for about 30 seconds. Quit CAM from its tray icon. Recording stops after at most 90 seconds, but camless waits for CAM to exit before restarting the service. Check **Settings → Service** and the fan speeds afterwards.
4. Open **Settings → Profiles and backup → Config folder → Open folder**. Review `cam.jsonl` in the new `kraken-z3-*.zip` before sharing it. It contains relative times, selected Z3 display commands and replies, transfer lengths and the timing of sensor reports. It excludes device identifiers, sensor readings and images. Nothing is uploaded automatically. If the app reports a problem, share that message instead.

The recorder observes CAM through Frida. It can miss a handle opened before it attaches. Export requires a frame with nearby transfer commands and at least one corresponding transfer reply. A reply can report an error. The recording cannot establish whether the cooler writes to flash.

### Manual developer capture

`tools/capture/` logs NZXT CAM's HID reports and WinUSB transfers passively using Python and `frida`:

```powershell
python -m venv frida-venv
frida-venv\Scripts\pip install frida
frida-venv\Scripts\python tools\capture\cam_usb_capture.py tools\capture\cam_usb_agent.js cam.jsonl 120
```

Start the capture script, launch CAM and trigger the feature within 120 seconds. Transfers log to `cam.jsonl` and bulk LCD frames save alongside it as `.bin` files (`q565_to_png.py` converts Q565 frames to PNG).

Frida must run as the same user as CAM (and elevated if CAM runs elevated). Scrub serial numbers, personal paths and screen images before sharing captures.

## Building and testing

```bash
cargo build --release --workspace
cargo test --workspace --release
```

Useful dev commands:

```powershell
.\scripts\package.ps1                               # build dist\camless-setup.exe (needs Inno Setup 6)
sh scripts/package-linux.sh                         # build dist/camless-linux-x86_64.tar.gz (Linux)
camless run --demo demo.toml                        # simulated devices for UI work
camless-gui --serve 127.0.0.1:30652 --config demo.toml --ui-dir gui/ui
```

On Debian/Ubuntu, building requires `libwebkit2gtk-4.1-dev`, `libgtk-3-dev` and `libudev-dev`.

Copy `gui/tests/data/demo.toml` to `demo.toml` for local UI development. Running `camless-gui --serve ... --ui-dir gui/ui` serves the frontend live at `http://127.0.0.1:30652/` so browser reloads pick up UI edits without rebuilding.

Run `cargo test --workspace --release` before opening a PR. Every new driver needs unit tests for its report builders and parsers.

## CI and releases

CI builds and tests Windows and Ubuntu 22.04 on every pull request, publishing `camless-setup` and `camless-linux` workflow artifacts.

Pushing a `vX.Y.Z` tag publishes a GitHub release (all three `Cargo.toml` manifests must match the tag version). Pre-release tags such as `v0.6.0-beta.1` publish as GitHub pre-releases offered only to the app's Beta update channel; plain `vX.Y.Z` tags publish as stable releases.
