# How camless works

camless splits into two native binaries (`camless` and `camless-gui` on [Linux](#linux)):

- **`camless.exe` (service)** talks to hardware, evaluates fan curves, sets lighting and drives the LCD.
- **`camless-gui.exe` (app)** edits `camless.toml` and displays status from the service. Closing the window hides it to the tray; use *Exit* in the tray menu to quit. Closing the app never stops fan control.

## Starting the service on Windows

If the service is not running, the app starts it and requests administrator rights (UAC) so CPU temperature reading works. If you decline UAC, the service runs unprivileged without CPU sensors and the app warns you.

*Settings → Service → Start as administrator without asking* avoids repeated UAC prompts by creating a scheduled task (`camless (<username>)`) that launches `camless-gui.exe --start-service` elevated. It is off by default and has three guardrails:

- It only works for an installation in `C:\Program Files\camless`, where only administrators can write.
- An elevated helper (`camless-gui.exe --set-up-task`) writes the task definition from the Program Files folder.
- Every installer run recreates the task for the installed binary, or deletes it if recreation fails.

The switch is unavailable on standard (non-administrator) accounts.

## CPU and GPU sensors

External dependencies are checked every 5 seconds and shown under *Settings → Software from elsewhere*:

- **PawnIO** (Windows): kernel driver used by FanControl and LibreHardwareMonitor to read CPU sensors (`C:\Program Files\PawnIO\PawnIOLib.dll`).
- **`IntelMSR.bin` or `AMDFamily17.bin`** (Windows): PawnIO's signed CPU module, placed next to `camless.exe` (or set via `pawnio_module` in `camless.toml` when not running as the installed administrator service in Program Files, which ignores `pawnio_module` and reads only next to `camless.exe`). When these files appear, the service retries PawnIO every 5 seconds for 30 seconds so CPU readings start without a restart. Administrator rights are still required.
- **GPU sensors** (Windows): NVIDIA cards report temperature, load and power through NVML. Other cards (AMD, Intel) report temperature and load via Windows' built-in GPU counters (the same ones Task Manager uses). AMD power comes from ADL when available; run `camless report` to inspect how power was read.
- **Chromium browser**: only needed when an LCD uses `mode = "web"`.
- **`curl`** (Linux): only needed for self-updates.

When a required component is missing, the app shows a prompt at startup naming the exact file needed. *Don't ask again* silences the prompt while keeping the status visible in Settings.

## Fan control

- **On-device curves.** Fixed duties and graphs driven by a device's own sensor (such as Kraken liquid temperature) are stored on the cooler itself, with fan offsets and limits baked in. The Kraken keeps running them if camless exits. Hysteresis and smoothing always run on the host.
- **Kraken X2: pump and fans together.** camless stores nothing on an X2 until its pump or its fans get a curve; until then the cooler runs the curves it has. Its firmware needs both on the same temperature points, so the first curve on one puts the other on a default curve (liquidctl's) until it gets its own. Stored curves stay for as long as the cooler has power, also while the PC is off (liquidctl's guide). Firmware before 3 stores no curves: camless sends the pump and the fans a duty instead, again every minute, so a preset needs the service running and there is no safety floor on the cooler. On a clean stop they get `failsafe_duty` or their fixed duty. After a crash camless sends nothing more; what this firmware does then is not checked.
- **Host-driven curves.** Everything else is evaluated by the service every `interval_ms`. Only changed duties are sent; unchanged duties refresh once a minute.
- **Kraken safety floor.** Every curve stored on a Kraken (including flat tables for host-driven duties) is raised to at least a ramp from 0% at 45 °C liquid to 100% at 55 °C. Even if camless hangs, the cooler speeds up on its own.
- **55 °C liquid override.** If any device reports liquid at 55 °C or above, camless forces every managed fan and pump to 100%.
- **Missing sensors.** Fans following a missing sensor hold `failsafe_duty` and are flagged in the app.
- **Live config reload.** Edits to `camless.toml` apply within one interval. Only changed channels update, so lighting animations do not reset when a curve changes. Invalid configs are rejected while the previous config stays active.
- **Clean exit and reconnects.** On stop, host-driven fans move to `failsafe_duty` (or their fixed duty) and LCDs return to their built-in liquid screen. Disconnected devices (sleep, resume, replug) are retried every 5 seconds.

## Temperature lighting

In **Lighting**, choose **Temperature** on any channel that supports **Fixed**. Each zone can follow the CPU, GPU or any available liquid sensor, including a cooler connected separately from an RGB hub. Use two to eight increasing whole degrees Celsius from 0 to 120 and one RGB color per point.

For example, a Control Hub can follow a Kraken's coolant temperature. Use the channel and sensor IDs from your setup.

```toml
[[light]]
channel = "control-hub/led1"
mode = "temperature"
sensor = "kraken-x3-2014.liquid"
temperatures = [28, 35, 40, 45, 50]
colors = ["238aff", "17d682", "ffce21", "ff781c", "ff173f"]
```

The preview shows the target color. The service samples once per cooling interval and smooths the temperature with a two-second exponential time constant. It blends RGB components linearly, holds the nearest endpoint outside the range and applies channel and global brightness. Faster polling can produce more samples than the controller accepts. The service keeps only the newest pending color per zone and skips unchanged colors.

A missing reading turns that zone off and resets its filter. On a clean shutdown the service returns cooling control first and requests black on managed NZXT temperature zones. Other brands use their existing hand-back behavior. Their last color may remain visible. On hubs that update all ports together, the same limitations as **Fixed** apply. If the service crashes or loses USB access, the last color can remain visible. Switch these zones to a standard effect before opening the profile with an older version.

## Other brands

Enabled with `[devices] other_brands = true` or *Settings → Devices → Other brands* (off by default). None of these hubs have been verified with camless on real hardware yet.

- **Strict device matching.** camless only opens vendor-defined HID collections (usage page `FF00` and above) matching known drivers, or specific USB serial IDs for HYTE and iBUYPOWER. Keyboards, mice and other peripherals are never touched or listed in `camless report`.
- **Vendor app yield.** Every 5 seconds camless checks for vendor software (`L-Connect`, `Sync_light`, `iCUE`, `HYTE Nexus`). If one starts, camless hands the hub back and closes it until the app exits. On Corsair iCUE LINK, camless also backs off for 60 seconds if it sees replies to commands it did not send.
- **Unassigned channels.** Fans without a curve stay on hardware/motherboard control. Exceptions: Corsair iCUE LINK runs in software mode with no fallback (unassigned fans hold 50%, pumps 70%, with a 50% or 70% pump minimum depending on model), hubs that take multiple fans per command hold unassigned ports at 50% or 70%, and the Asiahorse Umbra shares one duty across all fans.
- **Watchdogs and keep-alive.** HYTE Smart Hub and NP50 revert to firmware control 5 seconds after the last command, so keep `interval_ms` below ~4000 ms. Lian Li Uni Hubs, TL, Galahad II, Umbra and iCUE LINK also resend duties on every poll.
- **Static lighting only.** Other brands support off or one static color per channel. Unconfigured channels stay untouched, except on HYTE and iBUYPOWER hubs where setting any light sets all ports together (unconfigured ports go dark).
- **Hand-back on release or stop.** When yielding, stopping, or turning the setting off, camless sets `failsafe_duty` and hands hubs back to motherboard PWM, hardware mode or saved firmware mode where supported. Galahad II Trinity and Commander Pro have no hand-back command and stay at `failsafe_duty` (Galahad II LCD restores its estimated pre-camless pump duty and 50% fans). If camless crashes, HYTE Smart Hub and NP50 recover after 5 seconds; other hubs keep their last duty until restart or power cycle.
- **No flash writes.** camless never writes hub flash or EEPROM (firmware, saved modes or LED counts). [Protocol notes](protocol.md) lists excluded commands per hub.

## Motherboard fans

The NZXT N7 Z390 has a separate USB controller. Its three lighting channels and six fan channels appear without the motherboard setting or a scan. Fan curves apply only to ports reporting DC or PWM. Fans 1 to 6 are the headers `SYS_FAN1` to `SYS_FAN6`. On Windows the motherboard setting adds speed readings from the IT8625E chip, shown in the same section once they read a speed: `CPU_FAN` and `AIO_PUMP`, and `Board sensor` with a number for a counter that matches no known header. Those readings cannot be used to set a duty.

Experimental. Enabled with `[devices] motherboard = true` or *Settings → Devices → Motherboard fans*. The first five points are Linux; Windows works another way, see the last three.

- **Driver discovery.** Drives Super I/O hwmon drivers (`nct6775`, `it87`, `f71882fg`, `w83627ehf`) on the platform bus via `/sys/class/hwmon`. Chips are named by driver (`motherboard-nct6798`, `motherboard-nct6798#2`) in stable device order rather than volatile `hwmonN` indices.
- **Takeover and restore.** Headers stay under BIOS control until assigned a curve. Before taking a header, camless records its original mode in `~/.local/state/camless/taken-fans`, acquires `taken-fans.lock` (ensuring only one camless instance controls headers) and switches `pwmN_enable` to `1` (manual). Headers that refuse manual mode are skipped until restart.
- **Hand-back and crash recovery.** Removing a curve, turning the setting off, stopping the service or launching another fan tool restores each header's saved mode (falling back to automatic `2`, then full speed `0`). If camless crashes, headers keep their last duty until the next camless start restores them from `taken-fans` or the PC reboots.
- **Conflict detection.** Yields to FanControl, LibreHardwareMonitor, OpenHardwareMonitor, Argus Monitor, SpeedFan, CoolerControl and `thinkfan`. Does not detect lm-sensors' `fancontrol` shell script; do not run both together.
- **Permissions.** `install.sh` installs `/etc/udev/rules.d/72-camless-fans.rules`, granting the installing user write access to `pwm1`..`pwm9` and `pwm1_enable`..`pwm9_enable` only (no chip curve registers). The BIOS stops guarding any header camless controls, so keep pump curves safe.
- **Windows: the chip itself.** Windows has no driver for these chips, so camless reads and writes the Super I/O chip through PawnIO and its signed `LpcIO.bin` (from [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules/releases/latest)) placed next to `camless.exe`, the way LibreHardwareMonitor and FanControl do. Without the file camless touches no Super I/O port. With it, `camless report` and `camless sensors` list the fan speeds the chip counts (Nuvoton NCT6779D and NCT679xD, most ITE IT86xxE and IT87xxE) and set nothing. With the setting on, the headers also show in the app. camless sets headers on Nuvoton chips only; on ITE chips it reads speeds.
- **Windows: scan first.** camless cannot tell which header a fan is on, or whether the chip lets a header go. *Settings → Devices → Fan headers → Scan* runs each header at 100 % for 6 s, then at 50 % for 6 s, never lower, and watches which speed reading follows. Only a header a fan followed takes a curve and gets a card on the Cooling page; the others stay with the BIOS and are listed above the cards with their speed, or as having no fan. Results are kept in `header-scans.json` in the service's folder. Scan again after moving a fan. Other curves keep running during a scan, and it ends early if the liquid gets critical.
- **Windows: hand-back.** As on Linux: the mode and duty each header had are saved to `taken-fans` in the service's folder before the first write and written back when the curve is removed, the setting is turned off, the service stops, another fan program starts, or at the next start after a crash. See [protocol notes](protocol.md#motherboard-fans-on-windows).

## GPU fans

Experimental and off by default (`[devices] gpu = true` or *Settings → Devices → GPU fans*). Assign a curve based on GPU temperature, keep other fan control programs closed and check that the fans respond.

- **Windows feedback and retry.** *Cooling* shows the percentage reported by the driver alongside the percentage requested by the curve. Positive duties stay within the driver's limits; 0% returns the fan to automatic control (the card decides whether it stops). If the driver reports a stop, a return to automatic mode or a different target over at least three readings spanning two seconds, camless retries once. If that continues or recurs within 30 seconds, camless tries to return that channel to automatic control and shows a warning (with a separate warning if hand-back fails). Remove and reassign the curve to try again.
- **Windows (NVIDIA).** Uses NVML (`nvml.dll`, loaded by full path from `System32` or `NVSMI` so unprivileged folders cannot hijack an elevated service). Requires administrator rights. Saves state to `taken-gpu-fans` for crash recovery. Cards returning `NVML_ERROR_NOT_SUPPORTED` are skipped until restart.
- **Windows (AMD).** Supports cards with direct percentage control through ADL2 Overdrive5 (one shared fan channel, named `gpu-amd-<bus>-<device>-<function>/fan1`). Checks that the PCI address matches the card supplying `gpu.temp`, that percentage reads/writes and reset are supported, and leaves existing manual settings alone. Cards requiring Adrenalin tuning profile edits are unsupported. Saves the PCI address to `taken-amd-fan` for crash recovery.
- **Linux (AMD).** Uses `amdgpu` hwmon (`pwm1_enable` and `pwm1`) via `72-camless-fans.rules` with the same crash recovery as motherboard fans. RX 7000+ cards using `gpu_od` fan curves are not supported yet. Linux NVML requires root and is not used.
- **Hand-back and conflicts.** Non-AMD-Windows cards are named `gpu`, `gpu#2`, etc. Fans return to the card's curve when unassigned, on stop, when the setting is turned off, or when MSI Afterburner or any motherboard fan tool starts.

## History

The service records every sensor plus fan speeds and duties:

- **In memory:** the last hour at 1-second resolution.
- **On disk:** per-minute average and maximum in daily UTC CSV files under `history/` (in [the service's data folder](#service-data-files)), retained for 30 days (~300 KB/day with a Kraken and Control Hub).

*Monitoring → History* plots 10 minutes, 1 hour, 24 hours, 7 days or 30 days. Ranges of 24 hours and up draw the average line with a shaded band up to the peak. Drag horizontally to zoom time across all charts (loading finer data when available), vertically to zoom values on one chart, or double-click / click *Reset zoom* to reset. `camless run --demo` keeps simulated history in memory only.

On *Monitoring*, open *Layout* to rearrange charts, set a base size (*Compact*, *Default* or *Large*) and turn chart borders on or off.

- Drag the dots beside a title onto another chart to move it to that position, even in a different row.
- Choose a size below any chart. *Auto* follows the base size. Drag the bottom handle to set the plot height by hand, from 100 to 600 pixels.
- Drag the handle on the right to share space with the next chart in the row. The proportions adapt to the window width.
- Use the arrow keys on a focused handle to move or resize. Press Escape to cancel a drag. Dragging inside the plot still zooms in.

The app saves changes on this PC. Choose *Layout* again to hide the handles. *Reset layout* restores the original order, sizes and borders, including charts you enlarged. It keeps the time range and zoom.

## Games

Experimental and off by default (*Settings → Experimental → Games*). While off, camless does not inspect running windows or processes.

- **Detection.** Automatically recognizes games launched from Steam (`steamapps\common`), Epic Games and Xbox (`XboxGames`). Add or exclude executables and folders with `[games]` in [Configuration](config.md#games).
- **Sessions.** A session starts when a game takes focus and ends on exit, switching to another game, or after 3 minutes in the background. Sessions under 1 minute are discarded; the rest append to `history/sessions.jsonl` with play time, average FPS, 1% and 0.1% lows, temperature stats and Steam App ID.
- **Frame rates (Windows).** Captures `Microsoft-Windows-DxgKrnl` `Present_Info` (event 184) via ETW, matching Nexus and PresentMon. Runs only while a game is active, requires administrator rights and writes nothing to disk. Frames are tallied with a 2-second batch delay, 1% and 0.1% lows use 1%-wide frame-time buckets, and gaps over 1 second (loading screens) are skipped. Without admin rights, sessions still record play time and temperatures.
- **Games view.** Displays per-game cards (using local covers from Steam's `appcache\librarycache`, never downloading images) and daily sessions. Opening a session plots FPS, temperatures, loads and fan speeds from 30 minutes before start to 30 minutes after end, along with warm-up/cool-down timings, clickable FPS drop minutes (below 85% of average) and optional dashed overlay comparison against another session. Sessions older than 30 days keep their summary numbers after daily CSV history expires.

Run `camless fps` to test live foreground frame rate capture from the terminal.

## AI assistants (MCP)

`camless mcp` exposes a [Model Context Protocol](https://modelcontextprotocol.io) server over stdin/stdout backed by the local API. Writing curves rewrites the active config or profile file (comments in the TOML file are not preserved).

| Tool | Purpose |
|---|---|
| `get_cooling_state` | Current sensors, fan/pump channels (RPM, duty, assigned curve), curves and `failsafe_duty` |
| `get_sensor_history` | Up to 8 series over 10 minutes to 30 days (average, min, max, last and up to 30 points) |
| `get_game_sessions` | Recent game sessions with frame rates and temperatures |
| `set_fan_curve` | Add or replace a temperature graph curve and assign fans to it |
| `assign_curve` | Assign fans to an existing curve |

Curves created via `set_fan_curve` must pass safety validation on top of the normal [Fan control](#fan-control) safeguards:

- 2 to 16 points with strictly increasing temperatures up to 90 °C.
- Non-decreasing duty as temperature rises, ending at `failsafe_duty` or higher.
- `response_up` at most 10 s, `response_down` at most 60 s and `hysteresis` at most 5 °C.

The MCP server cannot modify fan limits, lighting, LCD or service settings.

Add to Claude Code:

```bash
claude mcp add camless -- "C:\Program Files\camless\camless.exe" mcp
```

On Linux, pass `~/.local/bin/camless mcp`.

For Claude Desktop (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "camless": {
      "command": "C:\\Program Files\\camless\\camless.exe",
      "args": ["mcp"]
    }
  }
}
```

## LCD rotation

In *Lighting → LCD Display*, select *Web page* or *Frames from a program* and click **Rotate**. Pick a preset or enter a clockwise angle under **Advanced rotation**. The field accepts `37.6` and `37,6`. The arrow keys adjust it by 0.1°. Match the tubes in the preview to the fittings on your cooler, then click **Save**.

camless rotates the complete picture, including any background the page handed over. The cooler draws the built-in liquid temperature screen itself, so it uses the nearest 90° preset. Switching back to a page or frames restores the precise angle. In the Z3 beta, changing the angle stops live updates. Preview the page again before restarting them.

## Web pages on the LCD

`mode = "web"` emulates NZXT CAM's Web Integration so pages like [KrakenDial](https://github.com/kleju13/krakendial) work unmodified:

- Launches a headless Chromium browser (Edge or Chrome 118+ on Windows; first found of Chrome, Chromium, Edge, Brave or Chromium snap on Linux) with GPU disabled and an isolated profile (`%LOCALAPPDATA%\camless\browser` or `~/.local/share/camless/browser`).
- Appends `?kraken=1` to the URL, injects `window.nzxt.v1` (`width`, `height`, `shape`, `targetFps`) and calls `window.nzxt.v1.onMonitoringDataUpdate` every second.
- Streams frames at up to `fps` (refreshing static pages once per second). If loading fails, falls back to liquid temperature and retries every 10 seconds. Test a page without hardware via `camless lcd page URL`.

For an offline [Kraken Z3 preview](protocol.md#z53-web-display), run `camless lcd page URL --z3 -o z3.png`. This renders the page at 320×320 with up to 255 visible colors.

### Kraken Z3 pages on Windows

This is an experiment, off until you start it. It requires the same version of the app and service on Windows, one Kraken Z3 (`1e71:3008`, firmware 5.11.0), the local API and Edge or Chrome. [A Z53 owner](https://github.com/kleju13/camless/issues/62#issuecomment-7868937247) confirmed live monitoring and the return to liquid temperature in beta.7. Custom angles and automatic slot reuse after a restart still need a hardware check.

**Preview and live updates can replace images left by NZXT CAM or an earlier session.** The cooler can also keep images after you stop. On the tested Z53, NZXT CAM used the same commands to clear and reuse occupied image slots for Web Integration. The recording does not establish how often CAM writes with an animated background or whether repeated writes wear out flash memory. See [the evidence and limits](protocol.md#image-slots-and-the-flash-splash-screen).

1. Keep the PC idle. Quit CAM from the tray, close other cooler control apps and check liquid temperature, pump and fans. Run the camless window as a regular user with the service running.
2. On the Kraken's LCD panel, select **Web page (experimental)** and enter the address of a page you trust. For a local KrakenDial server the default is `http://127.0.0.1:30640/`. Saving the address leaves the built-in screen active.
3. Choose **Preview on LCD**. Watch for up to two different images, then liquid temperature about five seconds after the first image. Check colors, orientation and cooling. If anything looks wrong, stop here. If liquid temperature fails to return, follow the [recovery steps](../CONTRIBUTING.md#test-the-kraken-z3-display).
4. If everything looks right, choose **Start live updates** within 90 seconds. Set **Live frame limit** from 1 to 15 fps. You can adjust it while the page is running. Faster updates mean more slot writes. Closing the window keeps the page running. **Stop** ends the session and requests the liquid screen.

The counter shows transfers confirmed by the cooler over the last two seconds. camless sends sensor readings once a second and skips identical images. A page showing only readings can show 0.5 or 1 fps. A still page can read 0 fps. Full checks make the first uploads slower. The faster path starts once this driver has written and verified all 16 slots. With a 15 fps limit and an animated KrakenDial background, [the Z53 owner reported about 13.5 fps on average](https://github.com/kleju13/camless/issues/62#issuecomment-7883838043). The counter cannot measure the panel's physical refresh rate.

After a restart, choose **Preview on LCD** as usual. camless uses empty slots first. If all existing slots match the web image layout, it automatically clears and reuses one inactive slot at a time as new images arrive. The slot table cannot tell which app created an image. Starting the service or saving the page address never clears slots or resumes playback, unless you turned on **Start with the PC**.

**Start with the PC** is off by default. You can turn it on while live updates run. The page then goes on without a preview when the service starts, and after sleep if it was on before. camless waits for the cooler's readings, for CAM to be closed and for the page to load, and tries again every 10 seconds until the first image is sent. After that, a page or a cooler that fails stays on liquid temperature until you start the page again, so a cooler that refuses images is not sent more of them. **Stop** ends it until the next start of the service. Changing the page address turns the setting off. A Z73 owner [reported that it works](https://github.com/kleju13/camless/issues/126#issuecomment-8072229884) on beta.16. It clears and reuses slots like the buttons do, and the page keeps writing for as long as the PC is on, so prefer a still page and a low frame limit.

If **Web Integration** reports a USB transfer timeout, note the full error. Check that the LCD returned to liquid temperature and cooling is normal. Leave the service running, keep CAM closed and choose **Preview on LCD** again. camless can reuse the interrupted slot if the device and the rest of the table still match. Restarting the service loses this information. If the preview fails, save the new error too. If it succeeds, check the LCD and cooling before choosing **Start live updates**.

If camless cannot find two usable slots, it leaves unrecognized images alone. Disable CAM startup, shut down the PC fully, switch off the power supply for 30 seconds, then power up with CAM closed and recheck cooling.

If CAM starts, the page stops responding, the cooler refuses an upload, cooling readings fail or the service shuts down normally, camless stops and tries to restore liquid temperature. Changing other LCD settings, global brightness or the API configuration also ends the session.

### Browser isolation and debugging pipes

camless communicates with the browser over inherited pipes (`--remote-debugging-pipe`, `--remote-debugging-io-pipes` on Windows) rather than an open `127.0.0.1` DevTools port. Its headless window is placed off-screen.

When the Windows service runs elevated, it spawns the browser as a child of Explorer so the browser inherits the pipes while running with the signed-in user's rights, then restores the new process, primary thread and token permissions to match Explorer's normal children. Notes on approaches that failed:

- `CreateProcessWithTokenW` with Explorer's token cannot inherit pipe handles.
- Reparenting to Explorer without fixing permissions caused Edge 157's sandbox to fail with `SBOX_ERROR_CANNOT_CREATE_RESTRICTED_TOKEN` (error 49) and hit a breakpoint dialog.
- Fixing only the token left the process at administrator integrity level, preventing Edge from starting its crash handler.

### Background loop offload API

Redrawing and capturing a full page for a video background is CPU-heavy (~170 MB RAM and 30-40% of a CPU core in Edge for KrakenDial). Pages aware of camless can offload a baked background loop to `window.nzxt.v1.camless.background` (available only in the top-level page under camless, capped at 64 MB):

- `begin(fps, frames)`: start a loop of 1 to 600 frames at 1 to 60 fps.
- `frame(index, png)`: upload frame `index` as a PNG data URL at LCD resolution.
- `end()`: start playback. The browser then renders the page transparently over the loop.
- `speed(rate)`: scale playback speed from `0` to `8`.
- `clear()`: return full-screen control to the page (also happens on navigation).

Each method returns a promise. In KrakenDial's camless mode at 10 fps (300 frames), this drops CPU usage from 30-40% to about 3% in Edge plus 5% in camless.

## Local API

Listens on `127.0.0.1:30641` by default (loopback only).

| Endpoint | Description |
|---|---|
| `GET /v1/status` | Devices, channels, sensors, curves and duties (`camless_core::status::Status`) |
| `GET /v1/history` | `?span=<sec>` (default 600, max 30 d) or `?from=<unix>&to=<unix>`, optional `&ids=<id,...>`. Returns up to 721 points per series with `avg` and `max` |
| `GET /v1/games` | Saved game sessions newest first (`{"sessions": [...]}`). Active game is in `/v1/status` |
| `GET /v1/board` | Windows, with `LpcIO.bin` next to `camless.exe`: the motherboard's fan speeds, read from its Super I/O chip when asked, at most once in 10 s (`camless_core::status::BoardFans`). 404 otherwise |
| `GET /v1/monitoring` | CAM Web Integration monitoring payload (`cpus`, `gpus`, `kraken`, `ram`). `cpus[0].frequency` is the CPU's speed now in MHz, averaged over its cores |
| `POST /v1/board/scan` | `{"device": "<id>"}` starts a scan of a motherboard's fan headers, `{"stop": true}` ends it. `header_scan` in `/v1/status` says how it goes. Requires `Content-Type: application/json` |
| `POST /v1/stop` | Stops the service cleanly. Requires `Content-Type: application/json` |
| `POST /v1/lcd/frame` | Pushes one raw RGBA or RGB565 big-endian frame (`Content-Type: application/octet-stream`) in `frames` mode. Returns 202, 409 (no matching LCD) or 429 (queue full) |
| `POST /v1/lcd/z3-web/{preview,live,stop}` | Kraken Z3 on Windows only. Preview and live use the saved Web page. Send exactly `{"confirm":true,"replace_slots":true}` for both to allow automatic replacement of matching images, or `{"confirm":true}` for both to preserve pre-existing images. Stop takes only `{"confirm":true}`. No URL, slot number or image is accepted. See `devices[].z3_web` in status for progress and errors |

Browser access from web pages is blocked: foreign `Host` headers receive `421` (preventing DNS rebinding), and requests with a cross-origin `Origin` or `Sec-Fetch-Site` other than `same-origin`/`none` receive `403`. There is no authentication, so any local process or signed-in user on the machine can access the API.

## Installs, updates and files

- **Windows installer.** `camless-setup.exe` (Inno Setup, `installer/camless.iss`) installs both binaries into `C:\Program Files\camless`. Because the service runs elevated, keeping its executable in an admin-only directory prevents unprivileged processes from replacing it. Upgrading stops the running app and service (`POST /v1/stop`), replaces both binaries and relaunches the app.
- **Updates.** The app checks GitHub releases on startup, downloads the installer or Linux tarball, verifies its SHA-256 checksum and applies the update. Choose **Stable** (releases only, default) or **Beta** (pre-releases such as `0.6.0-beta.1`, or `updates = "beta"` in `camless.toml`) under *Settings → About → Update channel*. `install.ps1` always installs the latest stable release.
- **UI notes.** Temperature readings stay neutral until they pass warning thresholds (45 °C liquid, 80 °C GPU, 85 °C CPU) and turn red at hot thresholds (55 °C, 90 °C, 95 °C). The left menu collapses to icons under 1000 px wide or via *Collapse menu*.

![Cooling with the menu collapsed to its icons, and the curves wider](screenshots/collapsed-menu.png)

### Service data files

The service writes daily `history/` CSVs, `history/sessions.jsonl`, and GPU recovery files (`taken-gpu-fans`, `taken-amd-fan`).

- **Default:** `history/` and `sessions.jsonl` live beside `camless.toml`; `taken-gpu-fans` and `taken-amd-fan` live in `%APPDATA%\camless`.
- **Installed elevated Windows service:** keeps all of them in `C:\Program Files\camless\data`. Writing directly into a user-writable folder while elevated would allow symlink redirection attacks. On first elevated run, the service safely imports existing daily CSVs and `sessions.jsonl` from beside `camless.toml`. Unprivileged runs continue writing beside `camless.toml`.

## Linux

Linux uses the same Rust drivers over hidraw and usbfs without running as root. Verified by community users on CachyOS (#89) and Debian 13 (#95).

- **Service.** Runs as your user via systemd (`camless.service`), enabled at login by `install.sh`. Inspect with `systemctl --user status camless` and `journalctl --user -u camless`. Without a systemd user session, the app starts the service directly.
- **Device permissions.** `/etc/udev/rules.d/71-camless.rules` tags supported USB devices with `uaccess` so the user logged in at the local seat can open them (not active at the login screen or over SSH alone, where Krakens continue running their stored curves). `nzxt-kraken3` and `nzxt-smart2` can stay loaded alongside hidraw; `corsair-cpro` conflicts with camless and must be unloaded (`sudo modprobe -r corsair-cpro` and blacklist it).
- **Sensors.** CPU temperature comes from hwmon (`k10temp`/`zenpower` on AMD, `coretemp` on Intel), load from `/proc/stat` and RAM from `/proc/meminfo`. CPU power via RAPL is root-only on modern kernels and usually unavailable. GPUs use NVML (`libnvidia-ml.so.1`) on NVIDIA and sysfs on `amdgpu`.
- **Other brands.** Lian Li hubs send raw 7-byte feature reports (`HIDIOCSFEATURE`) and read speeds via `HIDIOCGINPUT`. HYTE and iBUYPOWER serial ports (`ttyACM*`) are opened exclusively (`TIOCEXCL`), and udev sets `ID_MM_DEVICE_IGNORE` so ModemManager does not probe them.
- **Games.** Detects native and Proton/Wine Steam games (`steamapps/common`) plus `[games] add`. Wayland does not expose the focused window, so a game counts as played while running. ETW frame rates and `camless fps` are Windows-only. Covers are read from `~/.steam/steam`, `~/.local/share/Steam` or Flatpak Steam's local cache.
- **Desktop app.** GTK 3 + WebKitGTK 4.1 with an AppIndicator tray icon when the desktop provides `org.kde.StatusNotifierWatcher`. WebKit processes shut down when the window closes. On X11, camless sets `WEBKIT_DISABLE_COMPOSITING_MODE=1` to cut WebKit RAM usage (~200 MB vs ~430 MB). On Wayland, GPU compositing stays on to avoid black frames on KDE Plasma + NVIDIA (#89). If rendering glitches occur, try `WEBKIT_DISABLE_COMPOSITING_MODE=0` or `WEBKIT_DISABLE_DMABUF_RENDERER=1`.
- **Updates.** Downloads the tarball, verifies SHA-256, extracts to `~/.cache/camless/update` and runs `install.sh --update` (logging to `~/.local/state/camless/update.log`). Changed udev rules prompt via `pkexec`.

| Path | Contents |
|---|---|
| `~/.local/bin` | `camless` and `camless-gui` (override with `CAMLESS_BIN_DIR`) |
| `~/.config/camless` | `camless.toml`, `history/` and `sessions.jsonl` (respects `$XDG_CONFIG_HOME`) |
| `~/.config/systemd/user/camless.service` | systemd user unit |
| `/etc/udev/rules.d/71-camless.rules` | `uaccess` rules for supported USB devices |
| `/etc/udev/rules.d/72-camless-fans.rules` | Write access for motherboard and AMD GPU fan headers |
| `~/.local/share/camless` | WebKit data, LCD browser profile and `uninstall.sh` |
| `~/.cache/camless/update`, `~/.local/state/camless/update.log` | Self-update staging and log |
| `~/.local/state/camless/taken-fans` | Saved state of taken motherboard fan headers |

Run `~/.local/share/camless/uninstall.sh` to remove everything except `~/.config/camless`.
