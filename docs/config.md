# Configuration

The app manages the config for you. Use this page if you want to read or edit `camless.toml` by hand.

Config location:
- **Windows:** `camless.toml` next to `camless.exe` if present, otherwise `%APPDATA%\camless\camless.toml`.
- **Linux:** `camless.toml` next to `camless` if present, otherwise `~/.config/camless/camless.toml` (respecting `$XDG_CONFIG_HOME`).

Run `camless status` to see exact device IDs, channel names and sensor IDs for your machine.

## Profiles

A profile stores a complete setup (curves, fans, lighting and LCD) in `profiles/<name>.toml` beside `camless.toml`. When a profile is active, `camless.toml` only holds service settings and the active profile name:

```toml
interval_ms = 1000
failsafe_duty = 70
profile = "NZXT CAM"          # profiles/NZXT CAM.toml
```

You can also place curves, fans, lighting and LCD directly in `camless.toml` without using profiles (as in the example below). Fans omitted from a profile keep their last duty.

## Curves

Curves follow FanControl's model:
- Named curves: `graph` (on any sensor), `fixed` (constant duty), `mix` (`max`, `min`, `average` or `sum` of other curves), or `trigger` (separate load and idle thresholds).
- Graph curves support `hysteresis`, `response_up` and `response_down`.
- Each `[[fan]]` picks a curve and adds its own `offset`, `min`, `max` and ramp limits.

## Example

```toml
interval_ms = 1000
failsafe_duty = 70            # duty when a sensor is missing, and for host-driven fans on stop
light_brightness = 100        # global scale (0 to 100%) on top of per-light and LCD brightness
updates = "beta"              # "stable" (default) for releases only, "beta" for pre-releases too

[[curve]]
kind = "graph"
name = "Liquid"
sensor = "kraken-elite-v2.liquid"
points = [[25, 25], [35, 40], [45, 80], [50, 100]]

[[curve]]
kind = "graph"
name = "GPU"
sensor = "gpu.temp"           # also cpu.temp, cpu.load, cpu.power, gpu.load, gpu.power, ram.load
points = [[45, 25], [80, 80]]
hysteresis = 2                # sensor must move this far before duty changes
response_up = 2               # seconds to follow a rise
response_down = 10            # seconds to follow a fall

[[curve]]
kind = "mix"
name = "Case"
curves = ["Liquid", "GPU"]
function = "max"              # max | min | average | sum

[[curve]]
kind = "trigger"
name = "Boost"
sensor = "gpu.temp"
idle_duty = 30
load_duty = 70
load_at = 65                  # switch to load_duty at or above this
idle_at = 55                  # return to idle_duty below this

[[curve]]
kind = "fixed"
name = "Full"
duty = 100

[[fan]]
channel = "kraken-elite-v2/pump"
curve = "Liquid"
min = 40

[[fan]]
channel = "control-hub/fan1"
name = "Bottom"
curve = "Case"
offset = 5
step_down = 5                 # max % drop per second

[[light]]
channel = "kraken-elite-v2/ring"
name = "Top"                  # display name in camless
# mode: off | fixed | fading | spectrum-wave | covering-marquee | pulse | breathing
#       candle | rainbow-flow | super-rainbow | rainbow-pulse | tai-chi | water-cooler
# Omit mode to leave the channel untouched and only give it a name.
mode = "tai-chi"
colors = ["3232de", "ffffff"] # hex RGB
speed = "normal"              # slowest | slower | normal | faster | fastest
brightness = 100              # 0 to 100%; rainbow effects stay at full brightness

[[lcd]]
device = "kraken-elite-v2"
mode = "web"                  # liquid | frames (POST /v1/lcd/frame) | web
url = "http://127.0.0.1:30640/"  # web mode appends ?kraken=1
fps = 10                      # max frames per second in web mode
brightness = 100
orientation = 0               # clockwise degrees, 0 to 359.9 in steps of 0.1
# autostart = true            # Kraken Z3 on Windows only: show the page when the service starts
```

For a cooler mounted at an angle, you can set `orientation = 37.6`. Web pages and frames from the API use the exact angle. The built-in liquid temperature screen uses the nearest 90° preset. Before downgrading to an older version, save a 0°, 90°, 180° or 270° preset in web or frames mode for each profile that uses a custom angle, and turn off **Start with the PC** (`autostart`), which versions before 0.6.3-beta.16 refuse.

`camless import-cam` generates a config from CAM's files in `%APPDATA%\NZXT CAM\DataStorage\latest\user` (curves, fan nicknames, lighting and LCD mode). It knows the Kraken Elite 2024, the Kraken Plus 2024, the Control Hub and the RGB & Fan Controller `1e71:2011`; the import for the Plus and the `2011` has not been confirmed by an owner yet. CAM keeps no points for its Silent and Performance presets, so those fans get camless's own. On Linux, pass a copy of that folder from Windows.

## Games

Off by default. Enable in *Settings → Experimental → Games* or here. Steam, Epic and Xbox games are detected automatically; add custom executables or folders with `add` and exclude false positives with `skip`:

```toml
[games]
enabled = true
add = ["javaw.exe", 'D:\Emulators']
skip = ["wallpaper64.exe"]
```

On Linux, pass Linux paths in `add` (for example `'/home/you/Games'`). Windows games under Wine/Proton match by `.exe` name.

## Experimental devices

All experimental device groups are off by default. Enable them in *Settings → Devices* or under `[devices]`:

```toml
[devices]
other_brands = true           # Lian Li, Corsair, HYTE, Nollie, Asiahorse, iBUYPOWER
motherboard = true            # motherboard Super I/O fan headers (on Windows: needs LpcIO.bin, scan first)
gpu = true                    # GPU fans (Windows NVIDIA, Linux AMD)
```

For HYTE hubs (`hyte-smart-hub`, `hyte-np50`), keep `interval_ms` below ~4000 ms so their 5-second watchdog does not reclaim control between polls. See [Supported devices](devices.md) and [How it works](how-it-works.md#other-brands) for conflict and safety behavior.

## Commands

`camless` (`camless.exe` on Windows) also works as a CLI tool:

```
camless status               open supported devices and print channels, sensors and readings
camless list                 list connected NZXT HID devices
camless watch [seconds]      listen to HID input reports without writing (--raw for hex)
camless sensors              read CPU, GPU and memory sensors once
camless fps [seconds]        print foreground app frame rate every second (Windows, admin)
camless mcp [config]         run the stdio MCP server for AI assistants
camless import-cam [dir]     print a camless.toml imported from CAM (-o FILE to write)
camless check [config]       validate config and show curve assignments without opening hardware
camless run [config]         apply config and run curves (--verbose, --demo, --for SECONDS)
camless lcd liquid           restore the LCD's built-in liquid temperature screen (not on the Kraken Plus 2024)
camless lcd test [seconds]   stream a test pattern to the LCD (default 20 s)
camless lcd page URL         render a web page at LCD size and save a PNG (-o FILE, --for SECONDS)
camless lcd page URL --z3    preview the 320x320 Z3 palette in a PNG without sending anything to the LCD
```

`camless run --demo` runs with a simulated cooler and hub without touching any USB device.
