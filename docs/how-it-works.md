# How camless works

camless is two programs, `camless` and `camless-gui` on [Linux](#linux):
- `camless.exe` is the service. It finds NZXT devices, runs the curves, sets lighting and drives the LCD.
- `camless-gui.exe` is the app. It edits `camless.toml`, and the service applies every change within a second. Closing its window keeps it in the tray, and *Exit* in the tray menu quits it. Closing the app never stops fan control.

The app starts the service if it is not running. On Windows, it asks for administrator rights (UAC), so CPU temperature works. If the answer is no, the service runs without them and the app says so. The bottom of the sidebar always shows the service's state with a start or restart button, and *Settings → Service* starts, restarts and stops it.

*Settings → Service → Start as administrator without asking* stops the prompts. It is off until you turn it on, and Windows asks once then. The app sets up a scheduled task, `camless (<your user name>)`, that runs `camless-gui.exe --start-service` with your full rights, and from then on starts the service through it, also at logon with *Start with Windows*. The task has no trigger of its own. You may run and delete it without administrator rights, so turning the switch off needs none.

A task gives administrator rights to whatever it starts, so camless guards what that is:
- The switch works only for a camless in Program Files, where the setup puts it and only administrators write. A copy elsewhere, such as a build of your own, keeps asking through UAC.
- The task is written by a copy of the app that has administrator rights itself, `camless-gui.exe --set-up-task`, which the switch starts through UAC. It keeps the task's definition in its own folder until Windows has read it.
- The setup writes the task again after every install, for the camless it just installed. If that fails, it deletes the task, and the app asks through UAC again.

On a standard account the switch refuses: a task that runs as you could not give the service administrator rights.

## Software from elsewhere

Some of what camless does needs software that Windows or a Linux desktop may not come with. The service checks for it every 5 seconds and lists it in its status. *Settings → Software from elsewhere* shows each one, what it is for, and whether this PC needs and has it:
- **PawnIO**, on Windows: the driver that lets a program read the CPU's sensors. FanControl and LibreHardwareMonitor install the same one. Found at `C:\Program Files\PawnIO\PawnIOLib.dll`.
- **`IntelMSR.bin` or `AMDFamily17.bin`**, on Windows: PawnIO's signed module for this CPU's maker, which the service reads from its own folder (or `pawnio_module` in `camless.toml`). The CPU's maker comes from the registry, so the app says which file this PC needs.
- **A Chromium browser**, needed only while an LCD shows a [web page](#web-pages-on-the-lcd).
- **curl**, on Linux, for [updates](#installs-and-updates). The app checks this one itself.

When something this PC needs is missing, the app opens a dialog once each time it starts, with what camless found that needs it and how to get it. *Don't ask again* stops the dialog for that item; Settings still lists it. When CPU temperature is off and the list changes, the service tries PawnIO again every 5 seconds for 30 seconds, while the setup starts the driver, so CPU temperature starts once PawnIO and its module are in place, without a restart. Administrator rights are still needed on top. `camless report` names what is missing, without the folders.

## Fan control

- **Curves a device can run by itself are stored on it.** This means a fixed duty, or a graph on the device's own sensor (a Kraken's liquid temperature). The Kraken keeps running them if camless stops. The fan's offset and limits are folded in. Smoothing and hysteresis are host-only.
- **Everything else is host-driven.** camless reads sensors every `interval_ms`, runs the curve engine, and sends duties that changed. Unchanged duties are re-sent once a minute.
- **Safety floor.** Every table stored on a Kraken, including the flat ones for host-driven duties, is raised to at least a ramp from 0 % at 45 °C liquid to 100 % at 55 °C. If camless hangs, the cooler still speeds up on its own.
- **Liquid at 55 °C or above** on any device sends every managed fan and pump to 100 %.
- **Missing sensor:** the fans on that curve hold `failsafe_duty`, and the app marks them.
- **Config changes** apply within one interval. Only what changed is sent again: lighting effects do not restart when a curve moves. An invalid file is reported in the app, and the previous config keeps running.
- **On exit:** host-driven fans go to `failsafe_duty` or their fixed duty, and LCDs go back to their own screen.
- **Lost devices** (sleep, resume, replug) are reopened every 5 s.

## Other brands

`[devices] other_brands`, off unless you turn it on, lets camless drive other brands' fan hubs and LED controllers it has a driver for: Lian Li's Uni Hubs, Uni Fan TL controller, Strimer Plus V2 and Galahad II AIOs, Asiahorse's Umbra V2, Nollie's controllers, Corsair's iCUE LINK System Hub and Commander Pro, HYTE's Smart Hub and NP50, and iBUYPOWER's MiniHub. None of them has run with camless yet. Their own apps drive them too, so:
- camless opens only a HID device's vendor-defined collection (usage page `FF00` and up) of a model it has a driver for. Keyboards, mice and the other input collections of the same brand never match, and camless lists no other device of that brand, not even in `camless report`. The HYTE and iBUYPOWER hubs are USB serial ports, which camless opens only for those USB ids.
- While the brand's app runs, camless leaves the hub to it, by process name, as Nexus does: L-Connect for Lian Li, Sync_light for Asiahorse, iCUE for Corsair, HYTE Nexus for HYTE and iBUYPOWER. Nollie has no app camless waits for. camless checks every 5 s. When the app starts, camless hands back what it took, as below, and closes the hub; once the app quits, camless opens the hub again. An iCUE LINK hub that answers commands camless did not send is open in another program too: camless closes it at once, without handing it back, and takes it again only after a minute without such replies.
- A fan stays as the hub runs it until a curve takes it: on the motherboard's PWM, the hub's own curve or the duty saved in it. The iCUE LINK hub is the exception: camless puts it in software mode when it opens it, where it has no fallback, so camless holds the channels no curve sets at 50 % for fans and 70 % for pumps, and never runs a pump below 50 % (70 % on the H100i to H170i coolers).
- Some hubs take several fans' duties in one command: then the ones no curve sets run at 70 % (the 4-pin header on the NP50, the other port on the MiniHub), and the NP50's FP12 fans at 50 %. The Umbra runs all its fans at one duty.
- The HYTE Smart Hub and the NP50 take their fans and LEDs back 5 s after the last command, so camless sends them with every poll, and an `interval_ms` above about 4000 loses them. The Lian Li Uni Hubs, TL controller and Galahad II, the Umbra and the iCUE LINK hub get their duties again with every poll too.
- Lighting is off or one colour per light. camless changes a light only once the config sets it, and leaves the others as they are, except on the HYTE and iBUYPOWER hubs, which take their lights together: there the lights the config does not set go dark once it sets one. When camless lets go, the HYTE hubs go back to their own animation after 5 s and the MiniHub to the motherboard's ARGB; the others keep the last colour.
- Letting go hands the fans back: the Lian Li hubs and the Umbra to the motherboard's PWM, the TL fans to the motherboard's sync, the iCUE LINK hub to its hardware mode, the NP50 to the mode saved in it, and the MiniHub to the motherboard. The Smart Hub's watchdog takes its fans back on its own. The Galahad II and the Commander Pro have nothing to hand back to: camless leaves the Commander Pro's fans and the Trinity's fans and pump at the failsafe duty, and the LCD's pump goes back to the duty it ran at before camless, its fans to 50 %. camless never runs the Galahad's pump below 50 % (20 % on the LCD model).
- Turning the setting off lets go of the hubs within one `interval_ms`, like any config change.
- When the service stops, camless hands the hubs back as when it lets go, after it sets their fans to `failsafe_duty`, which they keep if the hand-back fails. If camless crashes, the HYTE Smart Hub and NP50 take their fans back 5 s later; the others keep their last duty until camless starts again or they lose power.
- camless sends nothing that writes a hub's flash or EEPROM: no firmware, saved modes, LED counts or settings. [Protocol notes](protocol.md) list the commands it never sends, per hub.

## Motherboard fans

`[devices] motherboard`, off unless you turn it on, lets camless set the motherboard's fan headers: a CPU fan, case fans, or the pump of an AIO without software, which takes its speed from a header. Linux only, so far, and experimental: nobody has run it on a motherboard yet.
- camless writes the files of the kernel's driver for the board's Super I/O chip (`nct6775`, `it87`, `f71882fg`, `w83627ehf`), as Nexus's `LinuxFanControlProvider` and lm-sensors' `fancontrol` do. It finds them in `/sys/class/hwmon` by the driver's name and by the chip being on the platform bus, so a GPU's or a USB device's hwmon never counts. A header is a `pwmN` with its `pwmN_enable`; its speed is `fanN_input`. A driver on hwmon's old interface, as `f71882fg` was, keeps them in its device's folder, which camless reads instead. A chip is named by its driver, as `motherboard-nct6798`; a second of the same is `motherboard-nct6798#2`, in the order of the chips' devices, which does not change between boots as `hwmonN` can.
- The BIOS keeps every header until a curve takes it. camless then notes the header's mode, sets `pwmN_enable` to 1 (manual) and writes the duty to `pwmN` as 0..255. If the chip does not take manual mode, camless gives the header back, says so, and leaves it out until the service starts again. A chip that went back to its own mode, as after a resume, is set to manual again. A header camless cannot write, such as `pwm10` past the udev rule's `pwm1`..`pwm9`, stays the BIOS's and is not listed.
- Letting go gives each header the mode it had, and the duty too if that was manual. A chip that refuses the mode gets automatic (2), then full speed (0), as Nexus falls back, and one that takes no mode at all gets the full duty. camless lets go of a header when its curve is removed, and of all of them when the service stops, after it sets the headers to `failsafe_duty`, when the setting goes off, and when another fan program starts. A header that does not go back stays camless's, and camless tries again at each scan, whatever the settings say by then. Before it takes a header, camless writes down what the header had in `~/.local/state/camless/taken-fans`. One camless at a time sets the headers: the one holding the lock on `taken-fans.lock`, which the kernel lets go of when that process ends, however it ends. If camless crashes or is killed, the headers keep their last duty until a camless starts again, which gives them what that file says; a restart of the PC gives them to the BIOS. A second camless running at the same time leaves the headers to the first.
- While another program that sets the headers runs, camless leaves them to it, by process name: FanControl, LibreHardwareMonitor, OpenHardwareMonitor, Argus Monitor, SpeedFan, CoolerControl and thinkfan. lm-sensors' `fancontrol` is a shell script, which camless does not see by name; do not run it beside camless.
- A header's files belong to root. `install.sh` installs `72-camless-fans.rules`, which gives the user who installed camless `pwmN` and `pwmN_enable` of each header on these chips, and nothing else: not the chip's own curve points. That is one user per computer: installing camless as another user gives the headers to that one. A user name with characters other than letters, digits, `.`, `_` and `-` gets no fan rule. A test checks the rule's text.
- The BIOS no longer protects a header camless sets. A pump's curve should not go low.

## GPU fans

`[devices] gpu`, off unless you turn it on, lets camless set the graphics card's fans. This is experimental. Use a curve based on GPU temperature and check the fans on the card. Leave other fan control programs closed.

On Windows, *Cooling* shows the percentage reported by the driver alongside the percentage requested by the curve. A positive command stays within the driver's limits. At 0% camless returns the fan to automatic control. Whether it stops depends on the card.

If the driver reports a stop, a return to automatic mode or a different target over at least three readings spanning two seconds, camless retries once. If that continues or happens again before 30 seconds of recovery, camless tries to return that channel to automatic control and shows a warning. A separate warning reports a failed handback. Remove and reassign the curve to try again after checking for other fan programs.

- On Windows, NVIDIA cards, through NVML (`nvml.dll`, which comes with the driver): `nvmlDeviceSetFanSpeed_v2` sets a fan's duty, within the card's `nvmlDeviceGetMinMaxFanSpeed`, and `nvmlDeviceSetDefaultFanSpeed_v2` gives it back to the card's curve. The rpm comes from `nvmlDeviceGetFanSpeedRPM`, on drivers that have it. Setting a fan needs administrator rights: without them, or on a card whose fans NVML does not set (`NVML_ERROR_NOT_SUPPORTED`, which no source rules out on GeForce cards), camless says so and leaves the fan out until the service starts again. Before it first sets a fan, camless leaves a file, `taken-gpu-fans` in [the service's folder](#the-services-own-files): if camless crashes or is killed, the card keeps the last duty until a camless starts again, which gives every fan back to the card's curve, whatever the settings say by then. camless loads `nvml.dll` from System32, or from NVSMI on older drivers, by its full path, for the GPU's sensors too: a service that runs as administrator must not load one from a folder the user's programs can write to.
- On Windows, an AMD card with direct percentage control through ADL2 Overdrive5 has one shared fan channel. camless checks that its PCI address matches the card supplying `gpu.temp`, that the driver supports reading and writing percentages and that the controller has a reset function. It leaves an existing manual setting alone when the driver reports one. Cards that require editing an Adrenalin tuning profile are unsupported. The recovery file `taken-amd-fan` holds the PCI address until the fan goes back to automatic control.
- On Linux, AMD cards, through the `amdgpu` driver's hwmon files, as the motherboard's headers: `pwm1_enable` 1 and `pwm1` for a duty, the mode it had to give it back. The same udev rule gives you those two files. Cards from the RX 7000 series on may not take a duty in `pwm1`: the kernel gives them a fan curve in `gpu_od` instead, which camless does not write. A card that refuses manual mode or the duty is left out once it refuses, until the service starts again. A crash is covered as on the motherboard. NVML needs root on Linux, which the service is not.
- AMD on Windows uses `gpu-amd-<bus>-<device>-<function>/fan1` so that replacing an NVIDIA card does not apply its old curve to a Radeon. The other drivers use `gpu`, then `gpu#2` for a second card. camless gives a fan back when its curve is removed and when the service stops, the setting goes off, or another program that sets them starts: the motherboard's fan programs and MSI Afterburner.

## History

The service records every sensor, and the speed and duty of every fan, while it runs:
- the last hour at one reading a second, in memory;
- each minute's average and highest value, in `history/` in [the service's folder](#the-services-own-files), one CSV file per UTC day. Files older than 30 days are deleted. A day takes about 300 KB with a Kraken and a Control Hub.

*Monitoring → History* shows them for the last 10 minutes, hour, 24 hours, 7 days or 30 days, a chart for each kind: liquid temperature, CPU and GPU temperature, load, power, fan and pump speeds, and the frame rate while Games is on. Liquid has a chart of its own, scaled close around its readings, so a change of a degree shows; the line at 55 °C, where every fan goes to 100 %, shows once the readings come near it. Each series gives its reading now, its average and its highest over the range. Pointing at a chart shows the readings at that moment, and a line marks it in the others. Dragging across a chart zooms in: sideways on a stretch of time, for every chart, which loads again finer where the history has it; up or down on the values of that chart; far both ways on both. A double-click or *Reset zoom* zooms out. The button in a chart's corner makes it as wide as the page and taller, and the app remembers it. Over 24 hours and more, a point stands for several minutes: the line is their average, and a shade above it shows how high they went. `camless run --demo` keeps its simulated readings in memory only.

On *Monitoring*, open *Layout* to rearrange charts, set a base size (*Compact*, *Default* or *Large*) and turn chart borders on or off.

- Drag the dots beside a title onto another chart to move it to that position, even in a different row.
- Choose a size below any chart. *Auto* follows the base size. Drag the bottom handle to set the plot height by hand, from 100 to 600 pixels.
- Drag the handle on the right to share space with the next chart in the row. The proportions adapt to the window width.
- Use the arrow keys on a focused handle to move or resize. Press Escape to cancel a drag. Dragging inside the plot still zooms in.

The app saves changes on this PC. Choose *Layout* again to hide the handles. *Reset layout* restores the original order, sizes and borders, including charts you enlarged. It keeps the time range and zoom.

## Games

Games is an experimental feature, off until you turn it on in *Settings → Experimental*. Not everyone wants a program that watches which game they play. Until then the service does not look at the program in front, and *Games* is not in the sidebar. Once it is on, the service follows the game in front:
- A program is a game when it runs from a Steam library (`steamapps\common`), an Xbox games folder (`XboxGames`) or an Epic Games install. `[games]` in `camless.toml` adds others and leaves some out (see [Configuration](config.md#games)).
- A session starts when a game comes to the front. It ends when the game closes, when another game comes to the front, or after 3 minutes in the background. Only time in front counts.
- Each session keeps its play time, its average frame rate, its 1 % and 0.1 % lows, the average and highest value of each temperature, and the Steam app id of a Steam game. Sessions shorter than a minute are dropped. The others go to `history/sessions.jsonl`, one JSON object a line, and stay there.
- The frame rate of the game in front also goes to the history, as the series `fps`.

Frame rates come from the presents that the graphics kernel reports through ETW: one event of `Microsoft-Windows-DxgKrnl`, Present_Info (184), of which camless reads only the process and the time. Nexus counts frames the same way, and PresentMon reads the same provider. The ETW session runs only while a game is played, needs administrator rights, and writes nothing to disk. Without administrator rights, a session still has its play time and temperatures.

ETW hands events over in batches, up to a second late, so frames are counted 2 s after they are shown. The 1 % low is the frame rate of the frame time that 1 % of frames took at least as long as: with 1 000 frames, the 10th slowest. Frame times are counted in buckets 1 % wide, so a low is within 1 %. A gap of more than a second between two frames is a pause, such as a loading screen, not a frame.

*Games*, at the bottom of the sidebar, shows the game being played, a card for each game with its average frame rate, 1 % low and play time, and the sessions by day. Picking a card shows only that game's sessions. A session opens on its own: what it came to, how its frame rate compares with the game's other sessions, and charts over it from the history: frame rate, CPU and GPU temperature and liquid temperature, and in the detailed view load and fan and pump speeds. The charts lie under each other on one time axis, from 30 minutes before the game to 30 minutes after it, with the game's time shaded, to show the PC warm up and cool down. Each is named on its left with the average of each series during the game, or the reading where the pointer is; *Game only* leaves that out. Under them, *Warming up and cooling down* gives each temperature before the game (the average of the half hour before), in it, its highest, how long it took to reach 90 % of its rise, and how long after the game it took to come back within 2 °C of before. Games played one after another cut each other's half hours: another game within them is shaded and named on the charts, and before and after stop at it. When a game ended in the half hour before, the PC may not have been at rest, so cooling down says only how far each temperature fell, as it does when the next game began before it had cooled down. Another session of the game can be picked to compare, and those past 30 days say they have no charts left: its lines are drawn dashed, without the games played around it, lined up with this game at its start and at its end, so both warm-ups and both cool-downs lie on each other. If it was shorter, a dotted line marks its end; if it was longer, what goes past this game's end is left out of the chart but not out of the numbers, which give both. A drag sideways across a chart zooms them all in on that stretch of time, and so does a click on one of the frame rate drops listed under them, the minutes it fell under 85 % of its average. A drag up or down zooms in on the values of that chart, so fans and a pump at different speeds come apart; *See it all* or a double-click zooms out. The button by a chart's name makes it taller. The history keeps 30 days, so older sessions keep their numbers but lose their charts. The game being played opens the same way, and its charts go on until it closes and for half an hour after. *Monitoring → History* charts the frame rate too.

Covers come from the Steam client's own cache on this PC, `appcache\librarycache` in Steam's folder, which holds the pictures of the games in a Steam library. camless downloads none. Games from other stores, and Steam games without a picture there, get their initials on a colour instead. `camless fps` prints the frame rate of the program in front once a second, to check that frames are counted. `camless run --demo` makes up a game in front, once Games is on, and three past sessions.

## AI assistants (MCP)

`camless mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server on stdin and stdout. An assistant such as Claude can use it to read the sensors and set fan curves. It asks the running service through the local API. It changes the config the service runs, or the selected profile if there is one. Like the app, it rewrites the whole file, so comments in it are lost.

| Tool | |
|---|---|
| `get_cooling_state` | the sensors; each fan and pump channel with its speed, duty and curve; the curves; `failsafe_duty` |
| `get_sensor_history` | up to 8 series over 10 minutes to 30 days: average, lowest, highest, last, and up to 30 points |
| `get_game_sessions` | the latest game sessions, with frame rates and temperatures |
| `set_fan_curve` | adds or replaces a graph curve on a temperature sensor and puts fans on it |
| `assign_curve` | puts fans on a curve the config already has, such as the one they had before |

A curve from `set_fan_curve` must speed the fans up as it gets hot:
- It has 2 to 16 points, and the temperature rises from each point to the next, up to 90 °C.
- The duty never falls as the temperature rises.
- The last point is at `failsafe_duty` or more.
- It takes at most 10 s to follow a rise and 60 s to follow a fall, with at most 5 °C of hysteresis.

The safeguards under [Fan control](#fan-control) still apply on top. The server cannot change fan limits, lighting, the LCD or any other setting. After a change, it waits for the service to read the config, then reports any error and the curve's duty.

To add it to Claude Code:

```
claude mcp add camless -- "C:\Program Files\camless\camless.exe" mcp
```

Until 0.6.0 (0.6.0-beta.6 on the beta channel) camless was in `%LOCALAPPDATA%\Programs\camless`. An assistant set up with that path needs the new one.

On Linux, the command is `~/.local/bin/camless mcp`.

Or to Claude Desktop, in `claude_desktop_config.json`:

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

Nexus has an MCP server for its cooling too, and this one was inspired by it.

## Web pages on the LCD

`mode = "web"` shows a page the way CAM's Web Integration does, so pages made for CAM, such as [KrakenDial](https://github.com/kleju13/krakendial), work unchanged:
- a headless Microsoft Edge (or Chrome, if there is no Edge) renders it at the screen's size, 640×640 on a Kraken Elite. On Linux it is the first of Chrome, Chromium, Edge and Brave that is installed, or Ubuntu's Chromium snap, which has not been tried yet;
- the URL gets `?kraken=1`, which tells a page it is on the cooler;
- `window.nzxt.v1` has `width`, `height`, `shape` and `targetFps`, and `window.nzxt.v1.onMonitoringDataUpdate` gets CAM's monitoring object every second;
- what the page draws goes to the screen at up to `fps` frames per second, and a page that stops changing is sent again every second.

The browser runs as the signed-in user even when camless runs as administrator, with its own profile in `%LOCALAPPDATA%\camless\browser` (on Linux `~/.local/share/camless/browser`), and it ends with camless. Its window sits off every screen: headless Chromium still makes one on Windows, and some versions show it as a blank white square on the desktop. camless drives it through two pipes (`--remote-debugging-pipe`) rather than a debugging port on 127.0.0.1, which every user and program on the computer could reach too. On Windows the browser takes the pipes as two inherited handles (`--remote-debugging-io-pipes`), which needs Edge or Chrome 118 or newer. If the page does not load, the screen shows liquid temperature and camless tries again every 10 s. `camless lcd page URL` renders a page once, without a device, to check it.

A camless that runs as administrator starts the browser as a child of Explorer, so it gets the signed-in user's rights and can still inherit the pipes. Windows then writes who may open the new process, its first thread and its token from camless's administrator token, and camless puts all three back to what Explorer's own children get. What did not work:

- `CreateProcessWithTokenW` with Explorer's token, which camless used with the debugging port: it passes no handles on, so the browser cannot get its pipes.
- Explorer as the parent with nothing else changed: Edge 157 could not copy its own token for its sandbox, logged "GPU process launch failed: error_code=49" (`SBOX_ERROR_CANNOT_CREATE_RESTRICTED_TOKEN`) and stopped at a breakpoint dialog on the desktop.
- The token put right but not the process: the page rendered, but the process kept an administrator program's integrity level, and Edge could not open itself to start its crash handler.

A browser is the heavy part of camless: KrakenDial with a video background takes Edge about 170 MB of memory and 40 % of one CPU core. Edge runs without a GPU, as CAM's Web Integration does, which saves it about 150 MB. The other LCD modes need no browser.

Most of that CPU goes to redrawing and capturing the whole page for every frame of a moving background. A page that knows camless can hand its background over instead. It bakes the background into a loop of frames once, and `window.nzxt.v1.camless.background`, which exists only under camless and only in the page itself, not in frames inside it, takes it:
- `begin(fps, frames)` starts a loop of 1 to 600 frames, played at 1 to 60 fps;
- `frame(index, png)` gives frame `index` as a PNG data URL at the screen's size;
- `end()` starts the loop once every frame is in. From then on the browser draws the page on a transparent background, and camless lays it over the loop, so the page should leave its own background out;
- `speed(rate)` plays the loop 0 to 8 times as fast;
- `clear()` gives the page the whole screen again, as does loading another page.

Each call returns a promise that resolves once camless has taken the message, or rejects with the reason it did not. A loop can take up to 64 MB in camless. KrakenDial's camless mode uses this. With a video background at 10 fps, Edge then takes about 140 MB and 3 % of a core, and camless 5 % playing a loop of 300 frames, against 30 to 40 % without it.

## Local API

| | |
|---|---|
| `GET /v1/status` | devices, channels, sensors, curves and duties, as `camless_core::status::Status`; the app reads this |
| `GET /v1/history?span=<seconds>&ids=<id>,<id>` | the readings over the last `span` seconds (600 by default, up to 30 days), or from `from` to `to` in Unix seconds in place of `span` (`to` is now when left out), at most 721 points a series: `from` and `step` in seconds, `count`, and for each series id its `avg` and `max` at every point, `null` where there was no reading. Ids are sensor ids, and `<device>/<channel>.rpm` or `.duty` for fans; without `ids`, every series |
| `GET /v1/games` | the game sessions kept, newest first, as `{"sessions": [...]}`. Each has `game`, `exe`, `start` and `end` in Unix milliseconds, `played` in seconds, `frames`, `fps`, `low1` and `low01` (`null` without frame rates), `temps`: `avg` and `max` by sensor id, and `steam`, the Steam app id, for a Steam game. The game being played is `game` in `/v1/status` |
| `GET /v1/monitoring` | CAM's Web Integration monitoring object (`cpus`, `gpus`, `kraken`, `ram`); pages in web mode get the same through `window.nzxt.v1` |
| `POST /v1/stop` | stops the service the way Ctrl+C does: host-driven fans to `failsafe_duty` or their fixed duty, the LCD back to its own screen; `Content-Type: application/json` only, so web pages cannot send it |
| `POST /v1/lcd/frame` | one frame for the LCD in `frames` mode at its size (640×640 on the Kraken Elite), raw RGBA or RGB565 big-endian, `Content-Type: application/octet-stream`; 202, 409 without such an LCD, 429 when two frames are already waiting |

It listens on `127.0.0.1:30641` by default and binds to loopback only. Web pages are kept out:
- A foreign `Host` header gets 421, so a page cannot reach it through DNS rebinding.
- A request a browser sends for a page elsewhere gets 403: one with an `Origin` other than the API's own address, or with `Sec-Fetch-Site` other than `same-origin` or `none`. Programs send neither header, and an address typed into a browser comes with `Sec-Fetch-Site: none`; a link to the API on a web page gets the 403.

It has no password. Any program on this PC can read it, send frames and stop the service, and so can another user signed in to the same PC.

## The app's look

Purple is the accent: the logo, primary buttons, active tabs, switches, sliders and links.

Temperature has its own colors on the Cooling curves: blue when cool, nearly white in the normal range, amber when warm and red when hot. On a card the color stops at the current reading and the rest of the curve stays grey.

Readings elsewhere stay neutral, so a GPU at 83 °C does not look like a fault. A number turns red only past its hot limit: 90 °C for the GPU, 95 °C for the CPU and 55 °C for the liquid. Past the warm limit (80 °C, 85 °C and 45 °C) a sentence at the top of Monitoring says so and links to Cooling. The corner of the menu reports only the service.

On Windows 11 the window's title bar has the page's colors, black in the dark theme. The page sends them from `--title-bg` and `--title-fg` in `app.css`, and the app sets them on the window. Windows 10 colors no title bars, so there the bar is only dark or light. On Linux the desktop draws the bar.

*Collapse menu* narrows the menu to its icons. The choice stays on this PC with the app's other preferences, not in `camless.toml`. Under 1000 px wide the menu is always narrow.

![Cooling with the menu collapsed to its icons, and the curves wider](screenshots/collapsed-menu.png)

The fonts are in `gui/ui`: Archivo for text, Saira for digits, and one glyph from Hanken Grotesk, the `&`, because Archivo's reads like an 8 in "RGB & Fan Controller". A new file in `gui/ui` also needs an entry in `gui/src/assets.rs`, or the app does not serve it.

## Installs and updates

`camless-setup.exe` (Inno Setup, `installer/camless.iss`) installs both exes in `C:\Program Files\camless` and asks Windows for administrator rights to do it. The service runs as administrator, so its program must be where only administrators write: in a folder of yours, any program you run could replace it. Run over an installed camless, the setup closes the app, stops the service through `POST /v1/stop`, replaces both exes and opens the app again, without the setup's rights. The app starts the service.

Until 0.6.0 (0.6.0-beta.6 on the beta channel) the setup needed no administrator rights and put camless in `%LOCALAPPDATA%\Programs\camless`. The setup moves such a copy: it removes the old exes, uninstaller, shortcuts and entry in Windows' list of apps, takes a PawnIO module along, and writes the task for *Start as administrator without asking* again. It runs nothing from the old folder, and it deletes there with your rights, not its own: the folder is yours, and a link in its place could lead anywhere. It leaves a folder that is a link alone. The app points *Start with Windows* at its new place when it starts. A `camless.toml` that you put beside the old exe stays there with its `profiles`, and camless goes back to the one in `%APPDATA%\camless`: move them there to keep those settings. This happens for the account that answers the UAC prompt. If you install with another account's administrator password, uninstall the old copy yourself in *Settings → Apps*.

The app asks GitHub for the latest release once each time it starts. *Update* downloads `camless-setup.exe`, checks it against the release's SHA-256, quits the app and runs the setup, so the app and the service always update together. Uninstalling keeps `%APPDATA%\camless` and the history unless you choose to delete them.

### The service's own files

The service writes history, game sessions (`history/sessions.jsonl`) and GPU recovery files. The history and the sessions are in the folder of `camless.toml`. `taken-gpu-fans` and `taken-amd-fan` are in `%APPDATA%\camless` whatever config the service runs, so that the next camless finds it. There is one exception: the installed service on Windows, while it runs as administrator, keeps these files in `C:\Program Files\camless\data`. In a folder of yours, a program you run could put a link in place of `history`, and the service would write wherever the link leads, with administrator rights.

The first time it uses that folder, the service brings over the history beside `camless.toml`, all of it or none: a service that stops halfway starts again the next time. It takes day files and `sessions.jsonl` only, and of those only the lines that are history or sessions. The old files stay. A service that runs without administrator rights writes beside `camless.toml` as before, so the two do not see each other's days.

*Settings → About → Update channel* picks what the app offers:
- **Stable**, the default, offers releases.
- **Beta** offers betas too: GitHub pre-releases such as 0.5.0-beta.1, then beta.2 and so on. Once they have been tried, the version itself comes out as the release, 0.5.0.

Back on Stable, camless keeps the version it has until a newer release comes out. `install.ps1` always installs the latest release, never a beta. In `camless.toml` the channel is `updates = "beta"`. On Linux, `install.sh` installs and updates camless; [Linux](#linux) has the details.

## Linux

The same service and app, built for Linux. They have run on NZXT hardware for two people: a Kraken Base, a 3+6 channel RGB & Fan Controller and a HUE 2 Ambient on CachyOS (#89), and two RGB & Fan Controllers `2010` on Debian 13 (#95). What was tested here: the build and the tests on Ubuntu 22.04, and on 24.04 `install.sh`, the systemd service, updates over it, `uninstall.sh` and the app with `camless run --demo`. What differs from Windows:

- **The service** runs as you, as the systemd user service `camless.service`, which `install.sh` sets up to start when you log in. Without a systemd user session, the app starts it, as on Windows. *Settings → Service* starts, restarts and stops it either way. `systemctl --user status camless` and `journalctl --user -u camless` show how it runs.
- **Devices.** camless opens their hidraw nodes, and usbfs for the LCD and the Asetek-made Krakens. The device files belong to root. `71-camless.rules` tags the models camless has a driver for, and no others, with `uaccess`, which gives them to the user logged in at the computer, as liquidctl's `71-liquidctl.rules` does. A test checks that the rules list exactly the drivers' models. The service drives the devices while you are logged in at the computer, not at the login screen or over SSH alone; a Kraken runs its stored curves meanwhile. CAM does not run on Linux, so nothing holds the devices. A kernel hwmon driver such as `nzxt-kraken3` can stay bound, as hidraw reaches the device beside it. The Commander Pro is the exception: `corsair-cpro` sends it commands whenever something reads its sensors, and their replies would mix with camless's, so camless leaves the hub alone until that driver is unloaded.
- **Sensors**, read as Nexus reads them on Linux. CPU temperature comes from hwmon: Tctl from k10temp or zenpower on AMD, the package from coretemp on Intel. Load comes from `/proc/stat` and memory from `/proc/meminfo`. CPU power comes from RAPL's energy counter, which only root can read since the PLATYPUS side channel, so the service usually has none. NVIDIA GPUs are read through NVML (`libnvidia-ml.so.1`, from the driver), AMD GPUs through amdgpu's files in sysfs.
- **Other brands.** A Lian Li hub's feature reports go out as they are, 7 bytes, where Windows pads them to the hub's report length, and its speeds come back through `HIDIOCGINPUT`, as in Nexus's `LinuxHidDevice`. The HYTE and iBUYPOWER hubs are `ttyACM` ports, found in `/sys/class/tty` by USB id and opened exclusively. The udev rules also tell ModemManager to leave them alone, as it would probe them for a modem.
- **Games** come from Steam libraries (`steamapps/common`): native games, and Windows games under Proton or Wine, whose path camless reads from the Windows path Wine runs them by, where `Z:\` is `/`. Proton and the Steam Linux Runtime are not games. Epic and Xbox games are not found; `[games] add` adds others. camless does not ask which window is in front (Wayland does not say), so a game counts as played while it runs, and its session ends when it closes. There are no frame rates, which come from ETW on Windows, and no `camless fps`. Covers come from Steam's cache in `~/.steam/steam`, `~/.local/share/Steam` or the Flatpak's `~/.var/app/com.valvesoftware.Steam/.local/share/Steam`, where Nexus looks for Steam.
- **The app** is a GTK window with the page in WebKitGTK, and a tray icon through AppIndicator. The icon shows only on a desktop that shows such icons (it asks for `org.kde.StatusNotifierWatcher` on the session bus): KDE Plasma, or GNOME with the AppIndicator extension. Without one, the window is the app, and closing it quits the app while the service keeps running. A second launch brings the open window to the front. WebKit runs only while the window is open: closing the window ends its web and network processes, and the next window starts them again. *Start at login* writes `~/.config/autostart/camless.desktop`, which opens the app in the tray. On X11, WebKit draws the page on the CPU, which takes its web process about 200 MB instead of 430 MB (measured on Xvfb): the app sets `WEBKIT_DISABLE_COMPOSITING_MODE=1` unless it is set already. On Wayland it leaves WebKit's GPU compositing on: drawn on the CPU, the window went black between updates on KDE Plasma's Wayland session with NVIDIA's driver (#89). If the window flickers or stays black, start the app with `WEBKIT_DISABLE_COMPOSITING_MODE=0`; if it stays blank on NVIDIA's driver, with `WEBKIT_DISABLE_DMABUF_RENDERER=1`.
- **Updates.** The app downloads `camless-linux-x86_64.tar.gz`, checks it against the release's SHA-256, unpacks it in `~/.cache/camless/update`, quits and runs its `install.sh --update`. That replaces both programs, restarts the systemd service (without one, it restarts the service the app started, from the new program, with the same config), installs changed udev rules if the desktop can ask for your password (pkexec), and opens the app again. It logs to `~/.local/state/camless/update.log`. Releases without the Linux tarball are not offered. The app updates itself only if it can write the folder it runs from.

| Linux | |
|---|---|
| `~/.local/bin` | `camless` and `camless-gui` (`CAMLESS_BIN_DIR` for `install.sh` puts them elsewhere) |
| `~/.config/camless` | `camless.toml`, the history and the game sessions (`$XDG_CONFIG_HOME/camless`) |
| `~/.config/systemd/user/camless.service` | the service, when there is a systemd user session |
| `/etc/udev/rules.d/71-camless.rules` | access to the devices camless drives |
| `/etc/udev/rules.d/72-camless-fans.rules` | for you: the motherboard's fan headers and an AMD card's fans, for *Motherboard fans* and *GPU fans* |
| `~/.local/share/camless` | the app's WebKit data, the LCD browser's profile and `uninstall.sh` |
| `~/.cache/camless/update`, `~/.local/state/camless/update.log` | the last update and its log |
| `~/.local/state/camless/taken-fans` | the motherboard headers camless has taken, and what they had, while it has them |

`~/.local/share/camless/uninstall.sh` removes all of it except `~/.config/camless`.
