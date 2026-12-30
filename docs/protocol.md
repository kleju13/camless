# Protocol notes

Wire-level notes for every device camless drives, including sources and failed experiments. Each driver module in `src/drivers/` also cites its sources at the top.

## Sources

- **liquidctl:** `kraken3.py` (PRs #882, #927, #932), `kraken2.py`, `asetek.py`, `smart_device.py` (`SmartDevice`, `SmartDevice2`, `Nzxt2023RgbController`, issue #541, PR #690), `ga2_lcd.py`, `commander_pro.py` and `control_hub.py`.
- **Linux drivers:** `nzxt-kraken3`, `nzxt-kraken2`, `nzxt-smart2`, liquidtux `nzxt-grid3`, `corsair-cpro`.
- **OpenRGB / OpenLinkHub:** `NZXTHue2Controller`, `LianLiStrimerLConnectController`, `NollieController`, Corsair iCUE LINK dimming limits.
- **[Nexus](https://github.com/hello-nexus/nexus):** `KrakenModel.cs`, `KrakenProtocol.cs`, `KrakenHub.cs`, plus `Peripherals`, `Cooling`, `Lighting` and `Conflicts` handlers for Lian Li, Asiahorse, Nollie, Corsair LINK, HYTE and iBUYPOWER.
- **[LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor)** (at `920c782`) and **[PawnIO.Modules](https://github.com/namazso/PawnIO.Modules)** 0.2.12 (`LpcIO.p`): Super I/O detection and fan tachometer registers for the motherboard fan speeds on Windows.
- **NZXT CAM 4.76.6:** static inspection of `@nzxt/cam-core` 71.9.3 (`index.node`), `service.exe` and Electron bundles with [rea](https://github.com/morluto/rea), live Frida captures (`tools/capture/`) and CAM profile files.

## Common transport notes

### HID framing

- NZXT reports are numbered; the report ID is the first command byte.
- Payloads are padded to at least 64 bytes. Longer reports exist (for example, the Control Hub's static color is 76 bytes).
- NZXT CAM opens devices exclusively (another process can open them but gets `Access is denied` on first read). `service.exe` (CAM Service) does not hold them.

### Linux transport

Verified on Kraken Base, RGB & Fan Controllers `2020`/`2010` and HUE 2 Ambient (#89, #95).

- HID uses hidapi 0.15's hidraw backend. A hidraw node represents a full USB interface; hidapi enumerates top-level collections from its report descriptor so usage-page matching matches Windows. Bulk LCD transfers and Asetek Krakens use usbfs (where Windows requires WinUSB).
- `linux/71-camless.rules` tags supported USB/hidraw nodes with `uaccess`. Existing hidraw nodes can retain old permissions until replug or reboot.
- `camless report` reads USB descriptors from sysfs (`descriptors`) and `/sys/class/hidraw/<node>/device/report_descriptor`, which require no write permissions.
- `nzxt-kraken3`, `nzxt-kraken2` and `nzxt-smart2` bind with `HID_CONNECT_HIDRAW`, so camless coexists with them.
- HYTE and iBUYPOWER hubs are CDC ACM serial ports (`/dev/ttyACM*`), discovered under `/sys/class/tty` by USB ID, opened exclusively (`TIOCEXCL`) in raw mode, and tagged `ID_MM_DEVICE_IGNORE` so ModemManager does not probe them.

### Hue 2 accessories

Applies to Krakens since X3 and all Hue 2 controllers:

- `20 03` → `21 03`: channel count at `[14]`, then six accessory IDs per channel starting at `[15]` (`00` terminates a channel).
- Names follow liquidctl's `Hue2Accessory`, plus `0x15` (`F120 RGB Duo`, observed on a `2020` in #105).
- Known LED counts from CAM captures: `0x19` = 8, `0x1d` (F360 RGB Core) = 24, `0x1e` (Kraken Elite ring) = 24, `0x1f` = 24. CAM defaults to 24 when unidentified. The LED count goes into byte 7 of `26 06` and the effect footer.

### Lighting brightness

No open-source reference has a hardware brightness command for NZXT lights (only Kraken LCD brightness via `30 02`). CAM stores `brightness` (`0..1`) beside colors in its profile.

- camless dims on the host: `Light::to_lighting` scales RGB colors by `light_brightness` (global) and per-channel `brightness` before passing them to any driver. `light_brightness` also scales LCD brightness before `30 02`.
- Rainbow effects (`spectrum-wave`, `rainbow-flow`, `super-rainbow`, `rainbow-pulse`) take no color arguments and stay at full brightness. Open question: capture CAM with `tools/capture/` while moving the brightness slider on a rainbow effect to see if a hardware brightness byte exists.
- Verified on Smart Device V2 `200f` (#88), Kraken Elite 2024 and Control Hub.

## Kraken Elite V2 (2024)

`1e71:3012` (verified on fw 1.2.0).

- **Init:** `70 02 01 B8 01`, then `70 01`.
- **Firmware:** `10 01` → `11 01`, version in `[17..19]`.
- **Status:** `74 01` → `75 01` (periodic `75 02` also arrives). Liquid = `[15] + [16]/10` (`ff ff` = faulty). Pump RPM LE at `[17]`, pump duty at `[19]`; fan RPM LE at `[23]`, fan duty at `[25]`.
- **Curves:** `72 01 01 00` (pump) or `72 02 01 01` (fan) + 40 duties for 20..59 °C liquid. Pump minimum is 20%.
- **Lighting:**
  - Static color (from CAM capture): `26 04 <ch> 00` + 24 × GRB, then `26 06 <ch> 00 01 00 00 18 00 00 80 00 32 00 00 01`.
  - Effects: `2A 04 <ch> <ch> <mode> <speed:2>` + 16 × GRB + `<dir> <count> <mode-flag> 18 03`.
  - Channels: ring = `0b001`, RGB header = `0b010`.
  - Packets faster than ~4 per 0.5 s or sent during LCD transfers are dropped.
- **LCD:**
  - Info: `30 01` → `31 01`, brightness at `[0x18]`, orientation at `[0x1A]`.
  - Settings: `30 02 01 <brightness> 00 00 01 <quarter turns>`. Orientation only rotates the built-in display; camless rotates streamed frames itself (verified on Elite 2024 fw 1.2.0, reported in krakendial#15).
  - For a custom angle such as 37.6°, camless rotates the pixels on the host before compression. The settings report still carries the nearest quarter turn (0 through 3). Fractional rotation has been tested in software only.
  - Tube orientation note (for UI preview): with the image upright, tubes sit at the bottom at 0° on Elite 2024 and on the right at 90° on Kraken Base (#68), implying 180° = top and 270° = left (not yet measured on Elite 2023, see below for Z3).
  - Built-in liquid screen: `38 01 02 00`.
  - Streaming per frame (captured from CAM 4.76.6 on fw 1.2.0, ~40 ms/frame):
    1. `36 01 00 01 08`
    2. Interface 0 (WinUSB), endpoint `0x02`, two bulk transfers: 20-byte header `12 FA 01 E8 AB CD EF 98 76 54 32 10` + `08 00 00 00` + u32 LE length, followed by the frame bytes.
    3. `36 02`
  - Format `0x08` is 640×640 [Q565](https://github.com/seritools/q565) (QOI adapted to RGB565, red in top bits). camless matches CAM's encoder byte-for-byte. Raw RGB565 (`0x06`) is acknowledged but never displayed.
  - No display mode switch is needed before streaming. `36 03` cancels a transfer. Replies are `[cmd+1, sub]` with result at byte 14 (`01` = ok).
- **CAM internal tables (`cam-core`):**
  - Image formats: `GifImage 0`, `GifAnimation 1`, `Rgba8888Be 2`, `CompressedRaw1 3`, `CompressedRaw2 4`, `Rgb888Be 5`, `Rgb565Be 6`, `Rgb565Le 7`, `Q565 8`, `Rgb888Le 9`.
  - Display modes: `Off`, `BootUpAnimation`, `FactoryBackupGraphic`, `FlashSavedGraphic`, `MemoryBucket`, `StreamingBuffer`.
  - Never use `MemoryBucket` (writes flash; bricked Elites in liquidctl #774, #907, #927).

## Kraken Plus 2024

`1e71:3014` (unverified).

- Uses the Elite V2 driver for the pump, the fans and the lights, with a 240×240 screen.
- **LCD: raw RGB565, not Q565.** `36 01 00 01 06`, header format `06`, 115200 bytes with the high byte first, `36 02`: the Kraken 2023's sequence on firmware 2. First frame of a stream is sent twice. No buckets: the firmware does not answer or refuses the bucket commands. From 0.6.4-beta.2; [an owner confirmed](https://github.com/kleju13/camless/issues/136#issuecomment-8207642489) `lcd test` and a KrakenDial page on theirs, upright.
  - **Sources:** [liquidctl PR #912](https://github.com/liquidctl/liquidctl/pull/912) (a still picture on a real Plus), [KrakenLCD](https://github.com/avery-404/KrakenLCD) (live frames on a real Plus) and [Nexus](https://github.com/hello-nexus/nexus-service) (`KrakenModel.cs`; it opens the session with `36 04`, which the other two do without).
  - **What did not work:** the Elite V2's Q565. Up to 0.6.4-beta.1 the Plus got `36 01 00 01 08` and [answered with code `16`](https://github.com/kleju13/camless/issues/136#issuecomment-8193102621), so no frame was sent and the liquid screen stayed.
  - **Replies:** only the end's is checked. KrakenLCD reads `01` in its byte 14 on every frame. The three sources ignore the start's reply, so camless goes on whatever it says. The Plus V3 (`1e71:3016`, not supported) [answers this start with `16`, the end with `01`, and shows nothing](https://github.com/liquidctl/liquidctl/issues/950). The Plus 2024 answered the start with `01` in that owner's test (camless prints any other code).
  - **Liquid screen after a picture:** the firmware does not go back to it. It answers `38 01 02 00` with `01` and [keeps the last picture](https://github.com/kleju13/camless/issues/136#issuecomment-8223160821). KrakenLCD's README says the same, and that a black picture sent before `38` left the screen black. So camless does not send `38` to the Plus: the service draws the temperature (`src/liquid_face.rs`) once a second in liquid mode and while a page or program sends nothing, and leaves a black picture, sent twice, when it stops. After a crash of the service the last picture stays. The drawn temperature has not been run on a Plus yet.
  - **Tearing:** KrakenLCD waits 30 ms between the pixels and `36 02`, and sends pictures that seldom change twice, or two pictures show mixed. camless does neither, as on the Kraken 2023.
- LCD dimensions are queried via `30 01` → `31 01` (width and height as u16 LE at `[20]` and `[22]`, falling back to 240×240).
- LED channels come from `21 03` (`[14]`, up to two channels: ring `0b001` and RGB header `0b010`). Queried up to 3 times on init because early replies can be empty.

## Kraken X3, Z3, 2023 and Elite 2023

`1e71:2014` (X3, verified fw 2.1.0, #140); `2007` (X3, unverified); `3008` (Z3, verified fw 5.11.0, #106 and #121); `300e` (Kraken 2023, verified fw 2.0.0, #29, #68); `300c` (Elite 2023, verified fw 2.1.0, #42, #64).

- Shares init, firmware, status layout and 40-point curve format (with safety floor) with Elite V2.
- **Status:** Z3 and 2023 models answer `74 01`. X3 does not; read periodic `75` reports (every 0.5 s).
- **Curves:** X3 and Z3 use `72 01 00 00` (pump) and `72 02 00 00` (fan, Z3 only). Kraken 2023 and Elite 2023 use `72 01 01 00` and `72 02 01 01`.
- **Lighting (X3 and Z3 only):** RGB header `0b001`, plus X3 pump ring `0b010` and logo `0b100`. Effects use `2A 04` with liquidctl's footer values (`40`, `8`, `1`). Static color is `2A 04` mode `00`, speed `32 00`, one GRB slot, footer `00 01 00 <value> 03`; off is black.
- **LCD:** Settings `30 02` and liquid screen `38 01 02 00` match Elite V2. Frames are rotated on the host.
  - **Kraken 2023 (fw 2, 240×240):** `36 01 00 01 06`, header format `06`, raw RGB565BE, then `36 02` (liquidctl `_send_2023_data_fw2`). First frame of a stream is sent twice (required after init).
  - **Elite 2023 (fw 2+, 640×640):** Same sequence with format `09` (`Rgb888Le`, BGR byte order; from Nexus `PushDirectFrame`, confirmed in #42).
  - **Z3 fittings (#121):** The [Kraken Z series manual, section 3.1](https://gzhls.at/blob/ldb/b/6/a/e/b8f75de2d94e213aa240b4524ad513651898.pdf#page=15) shows the default fittings on the right. The preview used to put them at the bottom like an Elite. With clockwise display turns the preview now shows right, top, left, bottom. A [Z53 owner](https://github.com/kleju13/camless/issues/121#issuecomment-7804184548) confirmed the preview with the tubes at the bottom at 270° in 0.6.3-beta.1, and confirmed AER lighting on the Z53 header. The HID rotation setting did not change.
  - **Z3 (all firmware) and 2023 models on fw 1:** Built-in display only, apart from the [Z3 web page](#z53-web-display) experiment on Windows, which requires a Z3 on firmware 5.11.0.
- **Source disagreements:**
  - **Curves:** Nexus sends newer tuples everywhere (or switches at fw 2.1.1). camless follows liquidctl/Linux (`01 00 00` for X3/Z3, `01 01 00` for 2023 models, confirmed on Elite 2023 fw 2.1.0 in #42).
  - **Kraken 2023 RGB565 endianness:** liquidctl uses big-endian, Nexus little-endian. CAM's format 6 is `Rgb565Be`, so camless follows liquidctl.
  - **Memory bucket deletion:** Nexus deletes all 16 buckets before streaming to Elite 2023. camless skips this to avoid flash writes (if frames are rejected while a stored image is displayed, that is the likely cause).
  - **LCD replies:** Elite 2023 fw 2 returns `05` in byte 14 on success (vs `01` on Elite 2024) and report `ff` with command bytes at `[14..15]` on refusal. camless waits up to 200 ms, accepts any `37`/`39` reply, and treats `ff` as refusal only for LCD commands on these models.

### Z53 web display

The [first KrakenDial recording](https://github.com/kleju13/camless/issues/62#issuecomment-7795152350) contained 49 pairs of bulk transfers on endpoint `02` (20-byte header with type `03`, then 103424 bytes). It missed the HID writes. Attaching after CAM opens the HID interface can miss its handle.

The [second recording](https://github.com/kleju13/camless/issues/62#issuecomment-7804292062) from the Windows 0.6.3-beta.1 diagnostic on the same Z53 (`1e71:3008`, firmware 5.11.0) shows CAM querying all 16 image slots with `30 04 nn`. All 31 transfers follow the same sequence. The recorder saves HID prefixes and bulk lengths only, so the image format comes from the first recording.

| Step | Observed on USB (`nn` is the slot) |
|---|---|
| Delete twice | `32 02 nn`, then `32 02 nn` again |
| Set up the slot | `32 01 nn <nn+1> <offset LE16> 65 00 01` for 101 pages of 1024 bytes each |
| Begin and send | `36 01 nn 00`, then 20 and 103424 bytes on endpoint `02` |
| End and display | `36 02`, then `38 01 04 nn` |

Slots run from `00` through `0f`, then `00` through `0e`. The same slot reused the same offset. Offsets did not follow slot order (slot 0 started at page 909, slot 6 at page 0). See [liquidctl's command definitions](https://github.com/liquidctl/liquidctl/blob/292dc561361cfbc0cdee155c26662131fe160989/liquidctl/driver/kraken3.py#L1039-L1180) and [Nexus's Z3 implementation](https://github.com/hello-nexus/nexus-service/blob/88c96ba10ed1f161f41670c3b559f891abc3133c/src/Peripherals/Nzxt/KrakenHub.cs#L2294-L2405).

An alternative that reuses a filled slot has its own problems. Nexus reports that the Z3 acknowledges the write but never shows the new image. A [Z73 owner using OpenKraken 0.4.1](https://github.com/davidboulay/OpenKraken/issues/8) reported repeated slot setup failures and reconnects on firmware 5.11.0 with its optimized stream. Static uploads still worked.

#### Capturing the replies

The [Windows beta.5 recorder](../CONTRIBUTING.md#kraken-z3-display-in-the-windows-beta) observes CAM with the camless service stopped. It records completed HID reads from the Z3, including overlapped reads completed through `GetOverlappedResult` or `GetOverlappedResultEx`. Other completion paths may be missed. Times are relative to the recorder start and describe host observations. They do not measure write latency inside the cooler.

Each `read` row has the two-byte `report` header and the following hex `fields`. Offsets include the report ID. Bytes 2..13 identify the device and never enter a recording. The recorder skips bulk payloads and keeps their lengths.

| Report | Fields kept |
|---|---|
| `31 01` | Busy flag at 29 |
| `31 03` | Display mode at 14 and, for mode 4, slot at 15 |
| `31 04` | Slot metadata at 14..22, as below |
| `33 01`, `33 02`, `37 01`, `37 02`, `39 01` | Status at 14 |
| `ff xx` | Echoed command at 14..15 for LCD families `30`, `32`, `36` and `38` |
| `75 01`, `75 02` | Header only, to see when telemetry interrupts a sequence |

The Z53 recording has `30 03` after the slot queries. The CAM 4.76.9 reply parser reads the active slot for display mode 4. This identifies the displayed slot. It cannot tell us which app created it. The interpretation still needs confirmation on firmware 5.11.0. Run `python -B tools/capture/inspect_z3.py recording.zip` to count replies separately from the outgoing sequence. Test offline with `python -B tools/capture/test_z3.py` and `node tools/capture/test_z3_agent.js`.

#### Selecting an existing Z3 image

The [second beta.5 attempt on the Z53](https://github.com/kleju13/camless/issues/62#issuecomment-7862172171) captured all 28 CAM frame sequences, slots 0 through 15 then 0 through 11. All 168 corresponding replies (`33 02` twice, `33 01`, `37 01`, `37 02`, `39 01` per frame) had byte 14 equal to `01`. A `75 01` sensor report came between a switch and its reply, and another between a delete and its reply. The two `ff 01` reports echoed the separate settings request `30 02 01 32 00 00 00 03`. Their meaning is unclear. There was no `32 04` or `32 05`.

At the start, `31 03` reported liquid mode (`02`) with all 16 slots occupied. Slot 0 started at page 0 this time. CAM only selected slots immediately after uploading to them. The recording did not show a readback in mode `04`, a switch to an older frame or a return to liquid.

The [Windows beta.6 test](../CONTRIBUTING.md#test-the-kraken-z3-display) checks those transitions on one `1e71:3008` running 5.11.0. It tries to claim interface 0 without bulk transfers. On HID it checks the LCD is idle, reads all 16 slots and queries the mode with `30 03`. It selects a different occupied slot matching the recording (asset = slot + 1, status 2, 101 KiB, asset type 1, graphics 1) only if the ranges are valid and disjoint. The metadata cannot identify the contents or owner.

Each switch (`38 01 04 nn`, then the built-in `38 01 02 00`) requires `39 01` with status `01` and matching `31 03` mode and, for mode 4, slot. The service checks cooling before and after, keeps polling during the five seconds and compares the final slot table. A failed switch, missing telemetry, critical temperature, configuration reload or normal service shutdown triggers an early attempt to restore liquid. No switch is retried. This test sends no `32` or `36` commands and cannot establish whether uploads use flash.

The [beta.6 result on the physical Z53](https://github.com/kleju13/camless/issues/62#issuecomment-7865453678) confirmed that interface 0 opened, an existing image appeared for about five seconds and liquid temperature returned. The service saw five cooling polls during the test and the final slot table was unchanged. This establishes mode selection and recovery with a CAM image. No pixels were sent over USB.

#### Image slots and the flash splash screen

The LCD reply parser in NZXT CAM [4.8.0](https://github.com/microsoft/winget-pkgs/blob/master/manifests/n/NZXT/CAM/4.8.0/NZXT.CAM.installer.yaml) and [4.76.9](https://github.com/microsoft/winget-pkgs/blob/master/manifests/n/NZXT/CAM/4.76.9/NZXT.CAM.installer.yaml) distinguishes slot operations from saving a splash image. In both versions of `index.node`, report `33` dispatches on byte 1. Subcommands `01`, `02` and `03` are setup, delete and move. Subcommands `04` and `05` are save to splash flash and delete flash. The corresponding request family is `32`. The two display modes `FlashSavedGraphic` and `MemoryBucket` are also distinct.

The beta recorder keeps all `32` subcommands. The Z53 trace has **31 setups, 62 slot deletions and zero explicit splash saves or flash deletions**. To check a diagnostic ZIP without connecting to a cooler, run `python -B tools/capture/inspect_z3.py path/to/kraken-z3-example.zip`. Unmatched payloads need manual inspection. The diagnostic only records selected commands, so it cannot establish that an unfamiliar transfer is safe.

The [Z63 cold start](https://github.com/liquidctl/collected-device-data/tree/eec3d02607fa9d399678e5fd466981bf6b5db1f3/NZXT%20Kraken%20Z63/02%20-%20capture%20initialization%20-%20inglor) on firmware 5.0.0 shows all 16 slots empty before the first upload. [Three other Z63 launches](https://github.com/liquidctl/collected-device-data/tree/eec3d02607fa9d399678e5fd466981bf6b5db1f3/NZXT%20Kraken%20Z63/03%20-%20additional%20captures%20-%20astowe1080) show occupied slots. In all four captures the LCD info reply (`31 01`) reports usable memory of 24320 at bytes 15..18 and a separate maximum flash size of 255 at bytes 27..28 (little endian, offsets from the report ID). These are different devices from the Z53 in #62.

Reconstructing the table from those four captures accounts for all 44 setups. Each picked the first free slot and the lowest free contiguous range large enough for the payload rounded up to KiB, excluding the 20-byte header. All 16 initially empty slots had one delete before setup. All 28 occupied slots had two, consistent with freeing space and then preparing the target. Each transfer had a `37 01` and a `37 02` with status `01`. Match the command and subcommand because `75 01` can arrive between a command and its reply.

The [Nexus warning about flash-backed slots](https://github.com/hello-nexus/nexus-service/blob/88c96ba10ed1f161f41670c3b559f891abc3133c/src/Peripherals/Nzxt/KrakenProtocol.cs#L41-L43) does not establish how the Z3 stores images. On the Z3, the evidence points to live image data in SDRAM.

- Photos of a [Z53](https://i.ytimg.com/vi/T6TriCh6F9I/maxresdefault.jpg), [Z63](https://habr.com/ru/companies/timeweb/articles/766452/) and [Z73](https://i.redd.it/5yyxkxc7o9yc1.jpg) show the same Kraken Z-HS Rev 3/A board marking. The Z63 has an Etron EM63A325BK and the Z73 an [ISSI IS42S32800J](https://www.issi.com/WW/pdf/42-45S32800J.pdf#page=1), both 32 MiB SDRAM. The Z53 photo does not resolve the memory marking. We do not know the board revision in #62.
- Sixteen such images occupy 1616 KiB. The STM32F469NEH6 visible on the Z73 has 512 KiB of internal flash. Programming even one uncompressed image there would typically take about 414 ms before erase time (25856 words at 16 µs each, [ST datasheet, table 50](https://www.st.com/resource/en/datasheet/stm32f469ne.pdf#page=128)).
- In the second Z53 recording the interval between observing the bulk payload call and the display request was 13 to 16 ms across 31 frames (median 14 ms). The shortest interval between payload calls was 1130 ms. These are host observations. There is time for background writes between frames, including slot metadata.

#### Z3 firmware and the read-only memory check

The [CAM 4.76.9 installer](https://github.com/microsoft/winget-pkgs/blob/master/manifests/n/NZXT/CAM/4.76.9/NZXT.CAM.installer.yaml) matches the SHA-256 in the linked manifest. In `@nzxt/cam-core/dist/firmware-update.exe`, the name `krakenz3_v5.11_0x2008_0x3008_157924_3919899167_2719072862.bin` precedes a 157924-byte payload at file offset `0x41a177`. SHA-256 is `37eed9e23e50b0e7a0f41414f02ea3e08d86eab5c8cdbaee5fc0b6f461b092b7`. Two copies in `index.node` match byte for byte. The version metadata is 5.11.0. The payload has high entropy, no recognizable plaintext Cortex-M vector table and an encryption field in the updater's naming scheme. We could not identify the firmware handlers for slot operations or establish what they persist. This was static inspection only. Never run the updater as part of the diagnostic.

The reply parsers in that version of `index.node` (RVAs `0x13b8dd2` and `0x13b7e28`) distinguish the following fields. Offsets start at the report ID. Multibyte fields are little endian.

| Query | Reply | Fields used |
|---|---|---|
| `30 01` | `31 01` | Usable KiB at 15..18, slot count at 19, width and height at 20..23, max flash size at 27..28, busy at 29 |
| `30 04 nn` | `31 04` | Slot at 14, asset at 15, status at 16, start and size in KiB at 17..20, asset type at 21, graphic count at 22 |

The [Windows beta check](../CONTRIBUTING.md#check-kraken-z3-lcd-memory) uses only those queries on the service's existing HID handle. It rejects busy, missing, truncated or mismatched replies. Bytes 2..13 identify the unit. Only a local SHA-256 of those bytes is used to match the two readings, and the ZIP omits it.

The [Z53 owner reported HTTP 409 on the first reading in beta.2](https://github.com/kleju13/camless/issues/62#issuecomment-7829002928). That version hid the underlying error. The Z53 capture confirms the order of the 17 queries but contains no replies. In beta.3 the check clears queued reports, ignores late replies for other slots and retries a missing reply once within the existing 400 ms budget for the whole table. A matching refusal stops the check. Reports must include every field through byte 29 for LCD info and byte 22 for a slot. Trailing HID padding is optional. The error dialog shows the failed step without raw reports or identifiers. The four Z63 recordings above replayed in the expected order, with 0 occupied slots in one and 16 in each of the others.

[The beta.3 error on the Z53](https://github.com/kleju13/camless/issues/62#issuecomment-7835306907) was `connect exactly one Z3`. Both beta.2 and beta.3 checked the connection flag on the driver's cached description. The service sets that flag only on the copy it publishes to the app. A single connected Z3 therefore failed the check before the first LCD query. A simulated Z3 reproduced the error. In beta.4 the service requires a single Z3 and uses its open driver to determine whether it is connected, just as it does when publishing status.

The [beta.4 report from the physical Z53](https://github.com/kleju13/camless/issues/62#issuecomment-7839818384) on firmware 5.11.0 shows 16 occupied slots after CAM and zero after the reported power cut. Each slot used 101 KiB. All 31 setup offsets in the earlier capture match this separate snapshot. Computing the address as slot number times 101 KiB would put every slot inside another slot's range in that snapshot.

A matching table after a full power cut warrants investigating persistent storage or reconstruction at startup. A cleared table supports volatile storage but cannot rule out writes followed by invalidation. The app relies on the owner to confirm the power cut and keep CAM from restarting. It cannot read image contents or prove that identical entries still point to the same pictures.

#### What can be tested

`camless lcd page URL --z3 -o z3.png` renders a 320×320 page and previews a type `03` payload on disk. The first recording supplied four complete images. Each has a 1024-byte palette followed by 102400 one-byte indices. The preview interprets the palette as RGBA, reserves transparent entry zero and uses up to 255 opaque colors. All four images round-tripped through the encoder without pixel changes at RGB565 precision. Color order and rotation still need a physical check.

The [Elite fast display mode](https://github.com/liquidctl/liquidctl/blob/292dc561361cfbc0cdee155c26662131fe160989/docs/developer/protocol/nzxt_x3-z3-2023.md#L85-L94) has no documented Z3 equivalent. [CoolerControl](https://github.com/codifryed/coolercontrol/blob/5e4ae4bb6a11a21ce86b579850c82399d1d74e49/coolercontrold/daemon/resources/liqctld/main.py#L363-L452) alternates two slots on Z3 but still deletes and recreates them. Other coolers separate live frames and saved files differently. For example, the [Ryujin II](https://github.com/vigilwire/ryujin-lcd/blob/9ff098fe3074eaa18869a63a04c3ea8ecca76871/docs/protocol.md#L13-L59) uses a separate live protocol and one unit stopped answering HID queries during streaming. Check cooling telemetry as well as the picture.

#### Experimental Z3 web pages on Windows

[Nexus](https://github.com/hello-nexus/nexus-service/blob/a9ec346f36608f0e34fde311e8e941f5b0bd3078/src/Peripherals/Nzxt/KrakenHub.cs#L2295-L2406) clears all 16 slots on entry, then rotates through them and recreates the target for each frame. Its [Z3 profile](https://github.com/hello-nexus/nexus-service/blob/a9ec346f36608f0e34fde311e8e941f5b0bd3078/src/Peripherals/Nzxt/KrakenModel.cs#L99-L104) specifies 15 fps. [OpenKraken #8](https://github.com/davidboulay/OpenKraken/issues/8) reports 2349 successful full static uploads on a Z73 with 5.11.0 after the optimized stream failed. Neither result proves the storage technology or long-term reliability on a Z53.

The [beta.7 controls](how-it-works.md#kraken-z3-pages-on-windows) send each changed page as a complete type `03` image. Only the private page renderer can supply pixels. The general frame endpoint remains disabled for this model. A saved URL never starts a session by itself. A preview sends up to two images at least 1200 ms apart, then switches to liquid and checks cooling. Live updates require a second manual confirmation.

The original 28 CAM uploads took 34 to 42 ms each from the first delete to the display ACK. Reading all 16 slots took 80 ms. A 15 fps target gives about 67 ms per frame. The maximum sustained frame rate with animation on a Z53 is unknown. A separate timer on the service thread takes the newest image between cooling ticks and skips duplicates. It never queues catch-up writes. The user can adjust the limit between 1 and 15 fps while live. The counter shows confirmed uploads over the last two seconds.

- Require one `1e71:3008` running 5.11.0, CAM closed, good cooling readings and a 320×320 idle LCD. Check screen mode (`30 03`), LCD info (`30 01`) and the target slot (`30 04 nn`) before each upload. The first upload requires liquid mode and at least two usable slots in a contiguous layout starting at zero.
- Prefer empty slots. Issue one `32 02 nn` as in the older Z63 captures and liquidctl, then append 101 KiB. When replacing an inactive image, use both deletes observed on the Z53 and preserve its original offset. A changed identity, mode or table stops playback.
- The desktop app warns before preview and live updates. Both requests must agree on `replace_slots`. Without it, only this open driver's verified images can be replaced. With it, pre-existing slots are eligible only if **every** occupied entry matches the observed format (asset = slot + 1, status 2, size 101 KiB, asset type 1, graphics 1). Metadata cannot identify the contents or owner. Recheck the target just before the first replacement. Clear one slot per changed frame, never the entire table at startup. Count a slot as owned only after upload and verification. Dropping the driver loses ownership.
- Use the setup and bulk sequence above. Require matching command and subcommand with status `01` for each setup, deletion, transfer and display ACK. Ignore interleaved telemetry. Check the actual length of both USB transfers, the selected slot via `30 03` and the uploaded slot after display.
- Compare the entire table before and after each allocation, on resume after liquid and whenever any slot belongs to another application. Only when this driver has verified ownership of all 16 slots can it rotate through them using targeted checks. Recheck the device identity, capacity, busy flag, active screen and target metadata before reusing a slot at its exact previous offset. The slot must be inactive. Compare its identity and metadata again after display.
- A failed transfer can issue one `36 03` cancel, also present in beta.5. Never retry an image automatically. On failure, stop and attempt to restore liquid.
- This path never requests splash save or erase (`32 04`, `32 05`). Firmware writes of slot metadata to flash remain possible. The manual experiment is based on CAM's runtime behavior and the cold-start observations. Up to 0.6.3-beta.17 only betas had it. 0.6.3 has it too, off until its owner starts it, after a Z53 took 9000 images in 7 hours and a Z73 started the page with the PC. The warning about flash wear stays, since nobody has measured it.

[A Z53 owner testing beta.7](https://github.com/kleju13/camless/issues/62#issuecomment-7868937247) reported a successful preview, a return to liquid temperature, normal fan control and lighting, and 600 live images after freeing the slots outside camless. The counter showed 0.5 to 1 fps on a monitoring page. [With an animated KrakenDial background](https://github.com/kleju13/camless/issues/62#issuecomment-7883838043) at 20 or 30 fps and camless capped at 15 fps, the owner reported about 13.5 fps and a good-looking animation. The owner had to free slots with liquidctl again after each shutdown or restart. The old driver required two empty slots after losing its ownership record. Automatic replacement has been tested in simulation with the beta.4 offsets and still needs a physical restart test. These results do not establish flash endurance.

#### Interrupted Z3 transfers

[The Z53 owner in #62](https://github.com/kleju13/camless/issues/62#issuecomment-7907758643) reported `Z3 slot 4: Z3 transfer timed out` while the PC stayed awake. The LCD returned to liquid. Preview then failed with `unexpected LCD layout` until the owner cleared the slots with liquidctl. The first message means waiting for a WinUSB transfer exhausted the remaining frame budget. We do not know why, which of the two transfers stalled, or what the slot contained. The second message is reproducible with either a gap or an entry whose status is no longer 2. The old driver discarded the target allocation before sending the image.

In beta.10, both paths share a 450 ms deadline per frame, including all checks. Previously a frame reusing verified slots had only 150 ms for HID plus both USB transfers. Each HID exchange or screen check now has a 150 ms limit within the frame. Timeout messages identify header or image and the wait budget. A failure still cancels once during transfer and stops playback. The same owner then [ran KrakenDial for 7 hours at 1 fps on beta.10](https://github.com/kleju13/camless/issues/62#issuecomment-7991582934) without an error.

After an acknowledged setup and a failed transfer with `replace_slots` and an all-web layout, the open driver retains the intended table and target in memory. On the next manual preview in liquid mode, require the same device, capacity and all 15 other entries. The target must be empty, match the expected entry, or retain the exact asset, start and 101 KiB reservation with status 0 or 1 and type and graphics fields each 0 or 1. These incomplete values are simulated possibilities, not observed status meanings. They never authorize replacement without that driver's setup record. Recheck the target even when empty, use the normal delete count and original offset, then verify the entire table after display. A completely empty table follows normal allocation. Closing the driver loses the record. The two failure cases pass in simulation with the beta.4 offsets. Hardware recovery remains unconfirmed.

## Kraken X2 and M22

`1e71:170e` (X2, verified for pump, fans and lighting on firmware 6.2, in [#122](https://github.com/kleju13/camless/issues/122), and for readings and lighting on 2.1.8, in [#123](https://github.com/kleju13/camless/issues/123)), `1715` (M22, experimental). Both follow liquidctl `kraken2.py` and Linux `nzxt-kraken2`.

- Writes are padded to 65 bytes starting with report ID `02`. Settings persist while powered (including S5), not in flash.
- **Status:** Unsolicited report `04` twice per second, or 43 times in 10 s on an X62 with firmware 2.1.8 (#123). Liquid = `[1] + [2]/10`, fan RPM BE at `[3]`, pump RPM BE at `[5]`, firmware at `[0xb..0xf]` (`fw0.fw3` on fw 5+, `fw0.fw2.fw3` earlier). No duties reported. M22 sends firmware only.
- **Curves (fw 3+):** 36 points via `02 4d <base + i> <temp> <duty>` (base `80` fan, `c0` pump) at 20..49 °C then 50, 52, 54, 56, 58, 60 °C. Both channels must share the same temperature points (liquidctl `kraken2.py`, which stores its reset curves on both at `initialize` for that reason). All stored curves get the 45-55 °C safety floor. Fixed duties are stored as flat curves (only resent when changed). Pre-fw 3 uses volatile `02 4d <base & 70> 00 <duty>`, which liquidctl does not promise to last, so camless repeats it every minute also when it did not change (up to 0.6.3-beta.13 it did not). Nobody has set a duty on that firmware with camless yet, or checked how long one lasts. Minimum duties: 25% fan, 50% pump.
- **Nothing is sent on open (#123).** The cooler keeps the curves it runs until a channel gets a curve or a duty in camless, and reading it or setting its lights sends no `02 4d`. The first curve camless stores after opening the cooler comes with liquidctl's reset curve for the *other* channel, fans before pump as in `initialize`, so both are on the same temperature points; a channel left without a curve then runs that reset curve, not the one the cooler had. Up to 0.6.3-beta.10 camless stored both reset curves on every open, as liquidctl's `initialize` does, which replaced the cooler's own curves for anyone who only looked at it. The protocol has no known command to read the stored curves back. On an X62 with firmware 2.1.8, opening it and setting its lights did not change its cooling; that firmware stores no curves, so this does not show it for the ones that do. Not checked on hardware yet: that cutting power brings the cooler's own curves back.
- **Lighting:** `02 4c <dir | ch> <mode> <speed | step << 5>` + logo GRB + 8 ring LEDs RGB (channels: logo `01`, ring `02`; backward adds `10`). One report per color step. Supported modes: fixed/off `00`, fading `01`, spectrum wave `02`, covering marquee `04`, breathing `06`, pulse `07`, tai chi `08`, water cooler `09` (ring-only for marquee, tai chi, water cooler).
- **What its owner saw (#122, 0.6.3-beta.12):** the pump and the fans follow their presets, and the effects show on the logo and the ring. Water cooler keeps the cooler's own colors whatever is set, as liquidctl (no colors) and OpenRGB say, so its colors and brightness do nothing. Tai chi turns the same way with the reverse setting on; camless does not send `10` for it, and nobody tried it. CAM offers no reverse direction for it either. Spectrum wave without `10` runs the other way round than camless drew it; the logo's one LED goes red, blue, green without `10` and red, green, blue with it. Water cooler is blue on the top half of the ring and red on the bottom half, dim but for one bright spot. In [a video of CAM on an X2](https://youtu.be/YA__KKsN968?t=765) the spot goes round counterclockwise in about 5 s. [Timed on the owner's X2](https://github.com/kleju13/camless/issues/122#issuecomment-7971461060), one lap takes about 5, 4, 3, 2 and 1 s from slowest to fastest. `describe()` tells the window about water cooler and tai chi in `own_colors` and `one_way`.

## Kraken X31, X41, X61, X40 and X60

`2433:b200` (experimental; Asetek 690LC behind Silicon Labs USBXpress, follows liquidctl `Legacy690Lc`).

- Vendor-class USB (not HID): bulk out `02`, bulk in `82` (32-byte replies). Windows requires WinUSB bound via Zadig.
- Vendor request `02`: value `02` (clear to send) once on open; value `01` (flush) before each write-then-read transaction.
- **Lighting/setup:** `10` + color 1, color 2, alert color (RGB) + alert temp (kept at 45 °C red), interval 1, interval 2, on, fading, blinking, alert, `00 01`. Off is fixed black.
- **Duties:** `13 <duty>` (pump, 50..100%) and `12 <duty>` (fan, 0..100%). No stored curves; host resends every poll (100% until first duty).
- **Reply:** fan RPM BE at `[0]`, pump RPM BE at `[8]`, liquid = `[10] + [14]/10`, firmware `[0x17..0x1b]`.
- Never sends command `21` (writes flash on newer 690LC firmware).

## Control Hub

`1e71:2022` (verified).

- **Init:** `60 02 01 E8 01 01 E8 01`, then `66 01`.
- **Firmware:** `10 02` → `11 02`, version at `[0x11..0x13]`.
- **Status:** Periodic `67 02` reports. Fan mode at `[16+i]`, RPM LE at `[24+2i]`, duty at `[40+i]`, noise at `[56]`.
- **Duties:** `62 01 <mask> d1..d5`.
- **LED ports 1..5:** channel bytes `02`, `01`, `04`, `08`, `10`. Uses Elite V2's `26 04`/`26 06` and `2A 04` layouts.

## Smart Device V1 and Grid+ V3

`1e71:1714` (Smart Device V1: 3 fans, 1 LED), `1711` (Grid+ V3: 6 fans) (experimental; follows liquidctl `SmartDevice` and liquidtux `nzxt-grid3`).

- Writes padded to 65 bytes (output reports `01` of 1 byte, `02`/`03` of 64 bytes). Settings persist while powered, not in flash.
- **Init:** `01 5c` (detect fans/LEDs), then `01 5d` (start status reports). Without these, fans stay at 40% and ignore duties intermittently.
- **Status:** Report `04` (21 bytes, 5 Hz, cycling one fan per report). Fan = `[15] >> 4`, mode = `[15] & 3` (1 DC, 2 PWM, 0 none), RPM BE at `[3]`, volts = `[7] + [8]/100`, amps = `[9] + [10]/100`, noise at `[1]`, firmware `[0xb..0xf]` (`fw0.fw3`). On Smart Device, `[0x11]` is LED accessory count and `[0x10] >> 3` is type (0 = HUE+ 10 LEDs, 1 = Aer RGB 8 LEDs). Ports reporting nonzero RPM count as connected even if mode is 0.
- **Duty:** `02 4d <port> 00 <duty>` (0..100%, host-driven, no stored curves).
- **Lighting:** Two-report pair per color step for all 40 LEDs (GRB): `02 4b <mode> <dir> <speed | step << 5>` + first 57 bytes, then `03` + remaining 63 bytes (backward adds `10` to dir). Modes: fixed/off `00`, fading `01`, spectrum wave `02`, covering marquee `04`, pulse `06`, breathing `07`, candle `09`.

## Smart Device V2, RGB & Fan Controller and HUE 2

- **Smart Device V2:** `1e71:2006`, `200d` (experimental), `200f` (lighting verified fw 1.13.0, #88). 3 fans, 2 LED channels.
- **RGB & Fan Controller:** `2009`, `200e` (experimental), `2010` (verified fw 1.13.0, Linux, #95). 3 fans, 2 LED channels.
- **RGB & Fan Controller (3+6 ch):** `2011` (lighting verified fw 1.7.0, #129), `201f` (experimental, fans only), `2019` (verified fw 1.7.0, #126), `2020` (verified fw 1.7.0, Reddit & #68). 3 fans, 6 LED channels.
- **HUE 2 / HUE 2 Ambient:** `2001` (4 LEDs, experimental), `2002` (2 LEDs, verified fw 2.6.0, #68; no ambient mode).

Follows liquidctl `SmartDevice2`, Linux `nzxt-smart2` and OpenRGB `NZXTHue2Controller`.

- **Shared with Control Hub:** `67 02` fan status (`67 04` voltage/current ignored), `62 01 <mask> d1 d2 d3` duties (0 stops fan; on DC fans 1% is ~9 V), and `20 03` → `21 03` accessories.
  - Because a Smart Device V2 `200f` (fw 1.13.0, #88) once dropped `20 03` right after `60 03` fan detection, camless retries `20 03` twice from `poll` and accepts late `21 03` replies. Without `21 03`, LED 1 on Smart Device V2 asks the user whether it is a case strip rather than guessing (H510 Elite units vary between strip and fans; liquidctl #338, PR #364).
- **Differences from Control Hub:**
  - **Init:** `60 02 01 E8 01 01 E8 01` (0.5 s interval), then `60 03` → `61 03` (fan detection). Skipped on HUE 2 (no fans).
  - **Firmware:** `10 01` → `11 01`, version at `[0x11..0x13]`.
  - **Lighting (`28 03` layout):** Single report `28 03 <ch> 00 <mode> <speed 0..4> 00 <01 backward> <color count> 00` + GRB colors. Channels are bitmasks (`1 << i`: `01`, `02`, up to `20`). Modes: `00` fixed/off (speed `02`), `01` fading, `02` spectrum wave, `04` covering marquee, `06` pulse, `07` breathing, `08` candle, `0b` rainbow flow, `0c` super rainbow, `0d` rainbow pulse.
- **3+6 channel controller quirks:**
  - `2011`, `201f`: ignore `28 03` (liquidctl #541; only `22 10`/`22 11`/`22 a0` `super-fixed` worked before lighting was disabled).
  - `2011`: up to 0.6.3 fans only. The [report of one with firmware 1.7.0](https://github.com/kleju13/camless/issues/129) has the `2019`'s output reports: `2a` and no `28`. After 0.6.3 it gets the same `2A 04` on bits `01..20`, and [its owner confirmed](https://github.com/kleju13/camless/issues/129#issuecomment-8173089229) on 0.6.4-beta.1 that the lights take colors set by hand, and that Fixed red is red. Its accessory report names `1f` on `led1`, where the owner has fans with LEDs in the hub.
  - `201f`: fans only until a `camless report` shows whether it has report `2a`.
  - `2019`: up to 0.6.3-beta.14 fans only, like the two above. The [report of one with firmware 1.7.0](https://github.com/kleju13/camless/issues/126) has output reports `10 12 20 22 24 26 2a 60 62 66 f2 fe e2 f4`: no `28`, and the same as the `2020` but for `2c 1c`. From 0.6.3-beta.15 it gets the `2020`'s `2A 04` on bits `01..20`, and [its owner confirmed](https://github.com/kleju13/camless/issues/126#issuecomment-8068021979) the colors on `led1`, `led2`, `led5` (AER RGB 2) and `led6` (HUE 2 Underglow), and the fan curves. `led3` and `led4` were empty.
  - The LED channels are not tied to the fan ports: that owner has the cooler's fans on `led2` with fan port 2 empty, so an empty port says nothing about the channel with its number.
  - `2020`: fw 1.7.0 lacks output report `28` in its descriptor (`10 12 20 22 24 26 2a 60 62 66 f2 fe e2 f4 2c 1c`). camless uses the RGB Controller `2A 04` layout on bits `01..20` (confirmed working on hardware; a CAM capture is still welcome to verify bit-to-port order).
- **Not implemented:** HUE 2 Motherboard (`200b`, OpenRGB only), NZXT B650E (`201b`, OpenRGB only), H1 V2 (`2015`, uses `75 02` reports).

## RGB Controller (2023)

`1e71:2012` (H5 Flow, [#121](https://github.com/kleju13/camless/issues/121#issuecomment-7804184548)) and `2021` (Reddit), both verified on firmware 1.5.0. The `2012` controlled F140 and F120 lighting separately from the Z53’s AER fans. Three LED channels, no fan speed control. Follows liquidctl `Nzxt2023RgbController` (PR #690).

- **Init:** Firmware `10 01` → `11 01` and accessories `20 03` → `21 03`. No fan init.
- **Lighting:** `2A 04 <ch> <ch> <mode> <speed:2>` + GRB colors + zero padding to byte 55 + `<02 backward> <count> <mode flag> 08 03` (channels `01`, `02`, `04`).
  - LED count byte is fixed at `08`.
  - `fixed` uses mode `00`, speed `32 00`; `off` uses black at speed `00 00`.
  - Pulse takes 1 color; mode flag is `08` for fading, pulse and breathing.
  - Covering marquee, tai chi and water cooler are omitted (liquidctl lacks covering marquee speed entries).
  - OpenRGB sends `28 03`; camless follows liquidctl (`2A 04`), which ran on hardware.

## NZXT Motherboard

### N7 Z390

`1e71:2005` (verified for six fan headers and lighting, firmware 1.6.0, in [#122](https://github.com/kleju13/camless/issues/122)). Interface 0, usage `ff00:0001`, has `28` and `60 62 66`. The [board manual](https://assets.cdn.nzxt.com/uploads/download/attachment/809/N7-Z390-Web_Manual-English-120419.pdf#page=7) lists LED1..3, SYS_FAN1..6, CPU_FAN and AIO_PUMP. The USB controller has six fan ports. Keep USB fan and LED numbering independent.

The commands follow liquidctl's `SmartDevice2` and Linux [`nzxt-smart2`](https://github.com/torvalds/linux/blob/master/drivers/hwmon/nzxt-smart2.c). Neither lists this PID. [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/master/Controllers/NZXTHue2Controller/NZXTHue2Devices.cpp) lists it with two lights and three fans. For the counts and behavior below, we inspected the N7 Z390 1.6 image bundled in CAM's `index.node` (`N7z390_v1.6_0x2005_48884_2285207632.bin`, SHA-256 `1e25b6354839df41fc7cd9206b46086e74ecc34082114ddb0a2eaabb4b0a0c37`). Addresses below are relative to `08000000`. No firmware was installed or sent to a device.

- Firmware `10 01` → `11 01` (version at 17..19). Accessories `20 03` → `21 03` (count 3 at 14, six slots per channel at 15, 21 and 27, routine `499A`). `28 03` takes channel bits `01 02 04` (`8B56`).
- Start reports with `60 02 01 E8 01 01 E8 01` only. **Skip `60 03`**. The controller detects fans at startup. Requesting detection again (`561A`, `5A26`) also runs the loop at `5A6E` that sets all six duties to 50%. This would change unassigned fans on open.
- `67 02` (`540C`) has 6 at byte 14, modes at 16, little-endian RPM at 24, requested duties at 40 and applied duties at 48. Ignore `67 04` for speed. `62 01` (`55E8`) takes a mask in byte 2 and a percentage at `3+i` for each selected bit `i` from 0 to 5. Only assigned DC/PWM ports get a duty. Unexpected reports or 3 s without speed data suspend control. Restart the report interval only. No `A2`, `64` or `66` needed.
- Run by its owner on 0.6.3-beta.11: `fan1` to `fan3` are `SYS_FAN1` to `SYS_FAN3`, each followed a fixed speed set on it alone, and their RPM followed. Effects showed on five AER RGB 2 fans on `led1` and four HUE 2 strips on `led3`. The `21 03` layout was `03`, then `0c` ×5, `00` ×6 and `04` ×4: six slots a channel and an empty `led2`, as the firmware image says.
- On 0.6.3-beta.12 `fan4` to `fan6` are `SYS_FAN4` to `SYS_FAN6`, and all six headers can be controlled.
- The first `20 03` went unanswered for 3 s while `67 02` and `67 04` came in; the second try got the reply. `60 03` is not sent here, so fan detection is not why.
- Not run yet: a DC fan, an accessory on `led2`.
- The service report includes the LED layout and fan modes, RPM and duties, omitting the unique id in bytes 2 through 13.

### N7 Z790

`1e71:201d` (verified for lighting on an N7 Z790, firmware 1.1.0, in #105).

- No open-source driver lists `201d`. Interface 0 (`ff00:0001`) exposes 63-byte output reports `10 12 20 22 24 26 2a f2 fe e2 f4` and input reports `11 13 ff 21 23 25 27 29 2b e3 f5` (no `28` and no fan reports `60/62/66/67`).
- CAM displays 4 RGB headers (`NZXT_RGB1`..`4`) and 7 fan headers (the fan headers belong to the Super I/O chip, not `201d`).
- Driven as a 4-channel 2023 RGB Controller (`10 01`, `20 03`, `2A 04` on bits `01`, `02`, `04`, `08`). No capture of CAM was needed: on the N7 Z790 (camless 0.6.2-beta.2) all four channels took colors and effects, and `led1`..`led4` are `NZXT_RGB1`..`4` in CAM's order. `21 03` named its accessories (`F120 RGB`, `F120 RGB Duo`), 24 LEDs each.

## Lian Li Uni Hubs

`0cf2:7750`, `a100` to `a106` (experimental, `[devices] other_brands`). 4 fan ports. Follows Nexus (`Peripherals/LianLi`, `LianLiLightingFrameWriter.cs`, `LianLiCoolingProvider.cs`).

- **Collection & transport:** Interface 1, usage page `FF72`, usage `A1`. Commands are 7-byte feature reports (ID `E0`, padded on Windows, raw `HIDIOCSFEATURE` on Linux). Speeds are read via 65-byte input report `E0` (`HidD_GetInputReport` in `winhid.rs` on Windows with 1 s interrupt write timeout; `HIDIOCGINPUT` in `hidraw.rs` on Linux).
- **Per-model registers & scaling:**
  - SL (`7750`, `a100`, Redragon `a106`): mode reg `31`, speeds from byte 1.
  - AL (`a101`): mode reg `42`, speeds from byte 1.
  - SL-Infinity (`a102`): mode reg `62`, speeds from byte 1.
  - SL v2 (`a103`, `a105`), AL v2 (`a104`): mode reg `62`, speeds from byte 2.
  - SL-Infinity and v2 map duty `0` → `1` and `1..9` → `10` (to prevent fan stall); others take `0..100`.
- **Fans:** Manual mode `E0 10 <reg> <10 << port>`; return to motherboard PWM `E0 10 <reg> <11 << port>`; duty `E0 <20 | port> 00 <duty>`. Wait >200 ms after entering manual mode before sending duty; only enter manual mode once per port (or after a >30 s wake gap) and resend duties every poll.
- **Speeds & firmware:** `E0 50 00` + input report gives 4 BE RPMs (>6000 ignored). `E0 50 01` + input report gives family at `[4]` and version at `[5]` (retried up to 3 times on attach).
- **Vendor conflict:** Yields to `L-Connect 3`, `L-Connect`, `LConnect3`, `LConnect` (ignores `LConnectService`). Hands ports back to motherboard PWM on yield/stop.
- **Lighting (static/off):**
  - 353-byte output report `E0 <30 | ch>` + R, B, G per LED (interrupt pipe on SL except `7750`, `HidD_SetOutputReport` on `7750`/SL-Infinity/v2). Scales R+G+B down to max 460 for hub current safety.
  - Commit `E0 <10 | ch> 01 00 00 <brightness> 00` (`00` full, `08` off), then latch `E0 60 00 <latch> 00 00 00` (`01`, or `04` on SL v2).
  - Quantity register (`E0 10 <reg> ...`) sends max fan count (4 or 6). SL-Infinity has two channels per port (inner 8 LEDs, outer 12 LEDs) and needs fan count + ARGB merge off (`E0 10 34 00 00 00 00`, 20 ms wait) before each frame.
- **Not implemented:** L-Wireless (`0416:8040`, WinUSB RF pairing with flash `RfSaveCfg` and clock-sync heartbeat).

## Lian Li Uni Fan TL controller

`0416:7372` (experimental, `[devices] other_brands`). Follows Nexus (`Peripherals/LianLiTl`, `TlLightingFrameWriter.cs`).

- Vendor HID collection with 64-byte input/output reports (`Usage::Vendor`). Framing: `01 <cmd> 00 00 00 <len> <payload>`. Drains queued replies (1 ms reads) before each command.
- **Handshake `A1`:** 3-byte fan records from byte 6 (`<80 | port << 4 | fan>` + BE RPM, >6000 ignored). Rejects late replies whose command byte is not `A1`.
- **Fans:** Duty `AA <addr> <duty>` (`12..100`, `0` → `1`). Disable/enable motherboard sync: `B1 <addr>` / `B1 <addr | 80>` (restored on release/stop).
- **Lighting:** `A3` + 20 bytes (`<port << 4> <addr> <mode> <brightness> <speed>` + color at `[5]`). Static: mode `03`, brightness 4, speed 2, count `1` at `[19]`. Off: mode `00`, `[18]` set.

## Lian Li Galahad II

Trinity `0416:7373`, Trinity Performance `7371`, LCD/Vision `7395` (experimental, `[devices] other_brands`). Follows Nexus (`Peripherals/Galahad2`, `LianLiAioProtocol.cs`) and liquidctl `ga2_lcd.py`.

- Uses TL's `01 <cmd> 00 00 00 <len> <payload>` framing on a vendor collection (64-byte output on Trinity; smallest >=1024-byte output on LCD, padded by hidapi).
- **Status `81`:** Fan RPM BE, pump RPM BE in first 4 payload bytes; LCD adds flag + liquid temp `[deg, tenths]`. Drops startup `1.0 °C` with 0 RPM. Reads up to 4 replies looking for command `81`; drops sensors after 3 missed polls.
- **Duties (host-driven, resent every poll):** `8b 00 <duty>` (radiator fans), `8a 00 <duty>` (pump, floored at 50% on Trinity and 20% on LCD).
- **Hand-back:** No hardware hand-back command. Trinity stays at `failsafe_duty`; LCD restores estimated pre-camless pump duty (linear map from open RPM, 800..3600 RPM → 20..100%) and 50% fans.
- **Not implemented:** Pump/fan lighting (`83`, `85`), H.264 LCD stream, firmware string (`86`), and HydroShift II (`1cbe:a034`, `a021`, `a068`; DES-encrypted WinUSB bulk).

## Lian Li Strimer Plus V2

`0cf2:a200` (experimental, `[devices] other_brands`). Follows Nexus (`Peripherals/Strimer`) and OpenRGB `LianLiStrimerLConnectController`.

- Collection `FF72:A1`, 255-byte interrupt reports (`E0`). 24-pin cable = zones 0..5 (20 LEDs each); 8-pin GPU cable = zones 6..11 (27 LEDs each).
- Static color: `E0 <30 | zone>` + R, B, G per LED, then `E0 <10 | zone> 01 00 01 00 00` (off = mode `00`), followed by global latch `E0 2C 0F FF 00 00 00 00`.

## Asiahorse Umbra V2

`1a86:fe04` (`[devices] other_brands`; fans and lighting verified on fw 1.2.1, Linux, #137). Follows Nexus (`Peripherals/AsiahorseUmbra`). Yields to `Sync_light`.

- Vendor HID collection, 64-byte input/output reports. Framing (after zero report ID): `52 42 <len> 00 <cmd> <args> <checksum>` (sum of preceding bytes).
- **Info `00`:** Model BE u32 at `[5]` (must equal `5`), firmware at `[17..19]`. Missed info reply does not drop the hub; duties still send.
- **Fans (single shared duty, no tach):** Take/release motherboard PWM with `08 01` / `08 00`; duty `FB <duty>` resent every poll.
- **Lighting:** Take control with `FD 01`, then static `03 FF FF 00 03 01 FF` + color in all 4 slots (off = `06`).
- **Excluded (flash/config):** `02`, `0B`, `0C`, `F9`, `FA`, `FC`, `FF`.

## Nollie ARGB controllers

16 models across `3061:4714`, `4716`; `16d2:1f01`, `1f11`, `1616`, `1617`, `1618`; `16d5:4714`, `4716`, `1f01`, `1f11`, `2a32`, `2a16`, `2a08`, `2c08`, `2a01` (experimental, `[devices] other_brands`). Follows Nexus (`Peripherals/Nollie`) and OpenRGB `NollieController`.

- Write-only lighting (no replies, no vendor conflict app). Sends each channel's max LED count in one static color or black.
- **Collection:** OS2.1 composite models (`2a32`/`2a16` interface 0; `2a08`/`2c08`/`2a01` interface 2) match `FF00:0001`; others match vendor collection by exact output report length.
- **Wide transport (16/32 ch):** 1025-byte reports `00 <wire_ch> <flag> <count BE>` + GRB from `[5]` in ascending wire order. Wire channels 15 and 31 always send with flags `1`/`2` and an 8 ms delay.
- **Chunked transport (others):** 65-byte reports of 21 LEDs (`00 <chunk + wire_ch * stride>` + GRB or RGB depending on series), followed by latch `00 FF`.
- **Excluded:** Standalone settings (`80`, `FE 02`), release (`FF`, `FE 01`), LED-count handshake (`FE 03`).

## Corsair iCUE LINK System Hub

`1b1c:0c3f` (experimental, `[devices] other_brands`). Follows Nexus (`Peripherals/CorsairLink`), OpenLinkHub and OpenRGB. Yields to `iCUE` processes/services and Corsair Link 4.

- **Transport:** Usage page `FF42`, usage `01`. 513-byte writes `00 00 01 <cmd> <payload>`, 512-byte replies (cmd at `[2]`, status `0` at `[3]`).
- **Lifecycle:** Firmware `02 13` (version at `[4]`, `[5]`, `[6..7]` LE). Enter software mode `01 03 00 02` (+ 500 ms wait); return to hardware mode `01 03 00 01` on release/stop.
- **Endpoint reads:** Close `05 01 01 <ep>`, open `0D 01 <ep>`, read `08 01 <ep>`, close. Check data type at `[4..5]` (up to 5 retries of 50 ms for late replies):
  - Devices `36` (type `21 00`): count at `[6]`, 8-byte records + serial.
  - LED counts `20` (no type check): connected when first u16 == 2, capped at 50.
  - Speeds `17` (type `25 00`) and temps `21` (type `10 00`): status `0` + LE value (temps in tenths).
- **Duties:** Single write on endpoint `18`: `06 01 <len LE> 00 00 07 00 <count>` + `<ch> 00 <duty> 00` per channel, resent every poll. Unassigned channels hold 50% (fans) or 70% (pumps); pump floors are 70% (H100i-H170i, TITAN II) and 50% (TITAN and other pumps).
- **Lighting:** Open endpoint `0D 00 22` (+ 40 ms wait), stream RGB frames via `06 00 <len LE> 00 00 12 00` + 508-byte chunks (`07 00` continuation). Byte `0` leaves an LED untouched (used for unconfigured devices; lit devices clamp to >=1). Per-port brightness dimming past 238/340/442 lit LEDs (66%/33%/10%).
- **External process detection:** Listens 2.5 s on open before taking control; backs off immediately (without hardware mode) for 60 s if any reply arrives for an unsent command.
- **Excluded:** `1A 01` (re-enumerate/power-cycle chain) and LCD commands.

## Corsair Commander Pro

`1b1c:0c10` (Commander Pro), `1b1c:1d00` (Obsidian 1000D) (experimental, `[devices] other_brands`). Follows liquidctl `commander_pro.py`. Yields to iCUE.

- 64-byte output report (no ID), 16-byte reply (`[0] == 0` for ok). Replies do not echo command ID, so each request drains input first (1 s timeout; waits an extra 1 s after a timeout before sending the next command).
- **Discovery (at open):** Probes `10` (4 bytes, `1` = connected), headers `20` (6 bytes: `0` none, `1` DC, `2` PWM).
- **Sensors & duties:** Temp `11 <probe 0..3>` → BE16 hundredths °C (drops <1 °C); speed `21 <fan 0..5>` → BE16 RPM (drops >10000 RPM); duty `23 <fan 0..5> <0..100>`.
- **No hand-back:** Leaves fans at `failsafe_duty` on yield/stop.
- **Linux caveat:** Refuses to open while `corsair-cpro` hwmon driver is bound (concurrent access scrambles replies).
- **Excluded:** `25` (on-device RPM curves), `28` (persistent fan type), `33..38` (LED commands).

## HYTE and iBUYPOWER serial hubs

All three are CDC ACM USB serial (`115200 8N1`, DTR+RTS on, exclusive open) and yield to `HYTE Nexus` / `HYTE.Nexus.Service` / `Nexus`. Requests flush leftover input, write, then read exact length or timeout (fan/LED writes have no reply). Experimental (`[devices] other_brands`).

### HYTE Smart Hub

`3402:0904`. 4 PWM fans, 4 ARGB ports. Follows Nexus `Peripherals/Hyte/SmartHub`.

- **Info & firmware:** `FF CC 01 00` → 20 bytes (`FF CC`, tach at `3+2n`/`4+2n`, `rpm = 60000 / (H + L/100) / 4`). Firmware `FF DD 02` → `FF DD 02 a b c d`.
- **Duties:** `FF CC 02 <port 1..4> <duty> 01`. 5 s watchdog restores flash duty (keep `interval_ms` < 4000 ms).
- **LEDs:** `FF EE 01 <port> 00 00 00` + 200 × GRB (607 bytes). Sends all 4 ports every poll once any light is configured; firmware animation resumes after 5 s.
- **Excluded (flash):** `FF CC 07`, `FF CC 0C`.

### HYTE Nexus Portal NP50

`3402:0901`. FP12 fans, 4-pin header, module/logo LEDs. Follows Nexus `Peripherals/Hyte/Np50`.

- **Info (heartbeat, 5 s timeout):** `FF CC 01 00` → 20 bytes (4-pin tach `[9..10]`, `rpm = 60000 / ((H*100 + L)/10 * 4)`; mode `[12]`: `01` software, `02` motherboard, `03` static; animation `[15..19]`).
- **Port info:** `FF CC 01 <port 1..3>` → up to 240 bytes of 12-byte module slots (stops at first empty type byte).
- **Mode & duties:** Software mode `FF CC 02 00 <mode> <static> 00 00 00 01 <anim> <RGB> <brightness>` (resent at most every 30 s if out of sync). Duties: 4-pin `FF CC 02 00 00 <duty>` + 6 zeros; port fans `FF CC 02 <port>` + 18 slots `<slot> 00 <duty>` + 6 zeros (unassigned: 50% FP12, 70% 4-pin).
- **Hand-back:** Reads saved mode via `FF CC 04 00` → 17 bytes (`[4]` mode, `[5]` fixed duty) and applies it live.
- **LEDs:** Cycle of 4 frames (`FF EE 01 <port> 01 68 00` + GRB, min 90 bytes, 4th frame empty; port 1 begins with 6-LED logo).
- **Excluded (EEPROM):** `FF CC 03`, `05`, `07`, `0C`.

### iBUYPOWER MiniHub

`3402:0900`. 2 PWM fan ports, 4 ARGB ports. Follows Nexus `Peripherals/Hyte/MiniHub`.

- **Control:** Firmware `FF DD 02` → 7 bytes. Fan mode `FF DD 05 <00 sw | 01 mb>`; LED mode `FF DD 03 <00 | 01>` (resets on power cycle, not flash). No watchdog; hands both back to motherboard on yield/stop.
- **Duties:** `FF DD 04 00 <port1> 00 <port2>` (`10..100`; unassigned port held at 70%).
- **Speeds:** `FF DD 06` → `FF DD 06 01 _ <p1> 02 _ <p2>`, `rpm = 60000 / (period * 0.4)`. Valid only while LED frames stream; median-filtered (5 of last 20 readings in 200..4000 RPM within 2%).
- **LEDs:** `FF EE 03 <port> 01 68 00` + GRB, padded to 50 LEDs (157 B) on ports 1..3 and 100 LEDs (307 B) on port 4. All 4 ports sent every poll when configured.

## Motherboard fans on Windows

Experimental (`src/drivers/superio.rs`, `src/drivers/board.rs`). The board's own fan headers are on its Super I/O chip, reached through I/O ports with PawnIO's signed `LpcIO.bin`. camless touches the chip only when `LpcIO.bin` is next to `camless.exe`:

- **`camless report` and `camless sensors`** read the tachometers and set nothing.
- **With `[devices] motherboard = true`** the service also shows the headers as a device and reads them every poll. On a Nuvoton chip it sets the outputs that a scan saw a fan follow and that have a curve. On every other chip it reads only.

Every byte follows LibreHardwareMonitor (`LpcIO.cs`, `Nct677X.cs`, `IT87XX.cs`, `KernelDriver/PawnIo/LpcPort.cs`, `RawSuperIoRegister.cs`):

- **`LpcIO` module:** `ioctl_select_slot` (0 = ports `2E/2F`, 1 = `4E/4F`), `ioctl_find_bars`, `ioctl_pio_inb`, `ioctl_pio_outb` for the keys and the monitor's ports, and `ioctl_superio_inb`, `_inw`, `_outb` for configuration registers, which do the index and the data port in one call. It allows the two configuration ports and the 8 ports of each base address the chip reports, nothing else, and keeps one chip per loaded module, so each slot loads its own copy.
- **Once per run:** the chips are found once for as long as the service runs, as LibreHardwareMonitor does at its start. Later reads touch only the monitor's index and data ports, at most once in 10 s whoever asks. A chip is found again only when its monitor stops answering, as a Nuvoton's does when the BIOS locks it again after sleep.
- **Always left:** a chip that was entered gets its way out even when a step in between fails.
- **Bus lock:** every port access is inside the mutex `Global\Access_ISABUS.HTP.Method`, which LibreHardwareMonitor, FanControl and other monitoring programs take for the same ports.
- **Nuvoton (NCT6779D, NCT6791D to NCT6799D):** enter with `87 87`, id at `20`, revision at `21`, monitor is logical device `0B` (`07`), base address at `60/61` read twice 1 ms apart, leave with `AA`. From NCT6791D on, bit `10` of register `28` locks the monitor's ports; camless clears it as LibreHardwareMonitor and Linux's `nct6775` do, the only bit it changes. Monitor index port base + 5, data base + 6, bank at register `4E`, vendor id `5CA3` (`4F` in banks `80` and `00`). Fan counts at `4B0`, `4B2`, `4B4`, `4B6`, `4B8`, `4BA`, `4CC`: `count = high << 5 | low & 1F`, `rpm = 1350000 / count`. Bank 0 is selected again after each pass.
- **ITE (IT8613E to IT8790E):** enter with `87 01 55 55`, id word at `20`, monitor is logical device `04`, leave with `02` to both ports. Vendor id `90` or `7F` at `58`. 16-bit counts, low `0D 0E 0F 80 82 4C`, high `18 19 1A 81 83 4D`, `rpm = 1350000 / (count * 2)`; register `0C` bits 4, 5 and 2 say whether fans 4 to 6 have one.
- **IT8625E** (`8625` at `2E`, revision `08`, monitor at `0A20` on the N7 Z390, #122): six counters, with fan 6 at `93/94` when bit 2 of `0C` is set. Both [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/920c782/LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/IT87XX.cs) and [frankcrawford/it87](https://github.com/frankcrawford/it87/blob/master/it87.c) use this pair. Follow LibreHardwareMonitor on Windows and leave the bank selector alone. No ITE fan outputs are written. On the N7 Z390 the second counter is the `AIO_PUMP` header: it followed the pump of the Kraken X2 wired there within a few RPM of the pump's own USB reading. The first is `CPU_FAN`: it read a speed once a fan was plugged in there. Counters 3 to 5 read 0 with every header of the board accounted for. Fan 6 gave no reading, so bit 2 of `0C` is likely clear there.
- **SMSC:** ITE's key ends with `55`, an SMSC chip's whole key. After an unknown id and ITE's way out camless sends `55` once more and leaves what still answers with `AA`, as LibreHardwareMonitor's `DetectSmsc` does. It reads no SMSC chip.
- **Nuvoton outputs** (`Nct677X.cs`): mode registers `102 202 302 802 902 A02 B02`, where writing `00` is manual (Linux's `nct6775` keeps the mode in the high nibble, so camless reads `mode & F0 == 0` as manual). Duty command `109 209 309 809 909 A09 B09`, `00..FF`. Duty read back at `001 003 011 013 015 017 029`; on NCT6797D, NCT6798D and NCT6799D the last two are read at `A09 B09`. So are they for id `D42A` on a board named `X870E Nova WiFi`, which LibreHardwareMonitor takes for an NCT5585D; on every other board that id is the NCT6796D-R. A banked write is index `4E`, data bank, index register, data value. Outputs per chip: 5 on NCT6779D, 6 on NCT6791D to NCT6796D, 7 on NCT6796D-R and NCT6797D to NCT6799D.
- **Taking and giving back an output:** before the first write camless reads the output's mode and command and writes them to `taken-fans` in the service's folder. It then writes mode `00`, the duty, and reads both back. A chip that keeps another mode makes the header read only until the service restarts. A duty that reads back more than 4 steps off, or a bus another program holds for more than 150 ms, is tried again the next time the service sets its fans; three failures in a row also make the header read only. Giving back writes the saved mode, then the saved command, as LibreHardwareMonitor's `RestoreDefaultFanControl` does, and reads the mode back: an output still in manual mode that had another, or in manual mode at another duty than it had, is not given back yet, keeps its line in `taken-fans` and is tried again. That happens when the curve is removed, the setting is turned off, the service stops, another fan program starts, or at the next start after a crash.
- **After a reboot** a `taken-fans` left by a crash is older than what the BIOS set. A volatile registry key (`HKLM\SOFTWARE\camless\this-boot`) tells: camless makes it only once it has settled the file with the chips found, so a file that waits for `LpcIO.bin` stays one from before the reboot. Its lines are dropped, except for an output that is still in manual mode: a BIOS that leaves outputs as it finds them, so that one gets back what the file says. A line whose output's mode could not be read stays for the next pass.
- **Which chip:** an output is kept under the chip's name and its monitor's address (`NCT6798D-0290`), and the service opens a chip by that address, so a chip that drops out when the chips are found again does not hand its place to another. A line for a chip that is not there is dropped as another board's only when every chip that answered was read.
- **After sleep** the BIOS sets the chip again. camless checks the mode of each output it holds every poll and sets one it lost again. A scan that was running ends and keeps nothing.
- **One camless at a time:** `taken-fans.lock` is opened with no sharing by the camless that sets outputs.
- **Scan** (`src/scan.rs`, `POST /v1/board/scan`): nothing says which header a fan is on, and LibreHardwareMonitor has no table for NZXT boards, so camless sets no header before a scan. One output at a time is held at 100 % for 6 s and at 50 % for 6 s, never lower, with every reading sampled at the end of each hold; then the output gets back what it had, and the next output is taken only once it has. A hold counts from a write that took: when the write failed or the BIOS took the output back, the hold begins again, and after three such times the header is taken as not followed. A read that failed gives no verdict. The output's own reading counts when it fell by 100 rpm and a tenth. Another header's reading counts only when it fell by 150 rpm and a fifth while its own output is read to have kept its duty, and is then named in the result; a reading whose output's duty camless does not read is never counted for another header. Only an output a reading followed takes a curve. Results are kept in `header-scans.json` in the service's folder, by device id and device name, and only from a scan that ran to its end. A scan ends early when the device is lost, the liquid is critical, a header does not go back to the BIOS, no step was made for 20 s, another fan program starts or someone stops it. FanControl's assisted setup works the same way; lm-sensors' `pwmconfig` stops each fan instead, which camless does not do.
- **Known limits of the scan:** a fan that slows down on its own while another header is held can still be taken for that header's, if its output's duty did not change. The cost is a curve on an output that drives nothing. A pump or a 3-pin fan that ignores the output reads as not followed and stays with the BIOS.
- **ITE outputs are not set.** `IT87XX.cs` needs the fan main control register, the extended PWM registers on newer chips and, on Gigabyte boards, the embedded controller told to let go first. None of it could be tried, so ITE chips stay read only.
- **Run on hardware:** Gigabyte B450 AORUS ELITE, IT8686E revision `02`, monitor at `0A40`. fan1 read 2273 rpm while the Kraken Elite on that header reported its pump at 2297 to 2305 rpm over USB; the empty headers read 0.
- **Run on hardware, a Nuvoton with outputs set (#105):** NZXT N7 Z790, id `D42A` named NCT6796D-R, monitor at `02A0`, camless 0.6.2-beta.7, by its owner. The speeds read matched NZXT CAM's. The scan held all 7 outputs in turn: a fan followed fan1, fan2, fan5, fan6 and fan7 (1904 to 2018 rpm at 100 %, 1107 to 1208 rpm at 50 %), so the scan's duty read back on those, the last two at `017` and `029`. fan3 kept 1896 rpm at both and fan4 read 0, an empty header; both stayed with the BIOS. fan3 is the speed wire of the owner's Kraken Base, whose pump takes its speed over USB: its reading follows the pump's speed on the Kraken's own card, a little later. On 0.6.2-beta.8 the curves on the five headers ran again after sleep and after a restart, with nothing done by hand: its owner heard it on a fan with an audible curve. Fixed speeds and curves were followed on the five. With the setting turned off the fans ran at the BIOS's speeds again.
- **Run on hardware, an ASUS board with outputs set (#140):** TUF GAMING B550M-PLUS, NCT6798D (`D42B` at `2E`), camless 0.6.3, by its owner. The scan saw a fan follow fan1 (1854 rpm at 100 %, 1145 rpm at 50 %) and fan3 (1308 and 775 rpm). fan2 kept its speed and fan4 to fan7 read 0. Both followed their curves: fan1 from about 590 rpm at 20 % to 1510 rpm at 80 %, fan3 from about 267 rpm at 0 % to 714 rpm at 45 %. Three minutes after the PC woke from sleep the chip was gone once (`the board's fan chip is gone`, base address `FFFF`), and came back later. The next sleep did not repeat it, and the cause is not known.
- **Not run on hardware:** any other Nuvoton chip. On the N7 Z790: what `taken-fans` does after a crash of the service. After sleep and a restart only the result was seen, that the curves ran again, not which of the steps above got them there.
- **Seen and not read:** the same board answers at `4E` with id `A3A3`, which camless names an unknown Winbond, Nuvoton or Fintek chip and leaves. The 7 headers camless shows are on the other chip.
- **Did not work:** the first run named the same board's second chip "8733, a Winbond, Nuvoton or Fintek chip". It is the IT8792E at `4E`, which the BIOS leaves in configuration mode, so it answers the id read after Nuvoton's key and then got Nuvoton's `AA`. Now an id byte of `86` or `87` after Nuvoton's key means an ITE chip already in configuration mode: at `4E` it is named and sent nothing more, at `2E` it is read as an ITE.
- **Not read yet:** NCT668x and NCT6701D (reached another way), the second ITE chip at `4E`, IT8655E and IT8665E (need a bank write first), Fintek and older Winbond chips. camless names the chip it found and leaves it.

## Graphics card fans on Windows

Experimental (`[devices] gpu = true`):

- **NVIDIA NVML** ([commands](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceCommands.html), [queries](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html)): `nvmlDeviceSetFanSpeed_v2` selects manual control for one channel; `nvmlDeviceSetDefaultFanSpeed_v2` releases it. Reported percentage is read separately from optional `nvmlDeviceGetTargetFanSpeed`, `nvmlDeviceGetFanControlPolicy_v2` and `nvmlDeviceGetFanSpeedRPM` (a missing reading is unknown).
- **Lost-control detection (#111):** On an RTX 5070 Ti, fans started and stopped after a few seconds; in 0.6.1, losing a fixed setting left the service waiting for its 60 s refresh. camless compares the driver's target against the last clamped command (tolerance 2 percentage points, allowing normal ramps), treats a reported stop or return to auto as a mismatch, and retries only the affected channel.
- **AMD ADL2 Overdrive5** ([ADL SDK](https://github.com/GPUOpen-LibrariesAndSDKs/display-library/tree/84c881cb2136f04287eb3af12de00a9e2867aa9e)): matches the WDDM card by PCI bus, device and function, and uses controller 0 (`ADL2_Overdrive5_FanSpeedInfo_Get`, `FanSpeed_Get`, `FanSpeed_Set`, `FanSpeedToDefault_Set`). Requires both percentage flags, reads RPM only when available, sets the user-defined flag on percentage writes, and skips invalid ranges or cards without direct control.
- Both Windows paths were exercised with simulated driver libraries on Linux; no physical GPU was verified by those tests.

## What did not work

Recorded from Kraken Elite V2 and Control Hub bring-up so future drivers do not repeat these dead ends:

- **Raw RGB565 (`0x06`) on Elite V2 LCD:** cooler acknowledged every frame and displayed nothing. Only Q565 (`0x08`) displays.
- **Sending `38 01 05 00` before LCD streaming:** guessed mode switch; cooler never answered. Streaming begins automatically on the first frame.
- **Combining 20-byte LCD header and frame into one bulk transfer:** timed out and `36 02` got no reply. Header and frame must be two separate bulk transfers.
- **Running LCD I/O inside the fan control loop:** one LCD error stalled fan updates for up to 12 s (6 s reply timeouts). LCD commands now time out at 500 ms, bulk transfers at 1 s, and frames are encoded off-loop.
- **Treating `ff 01` after lighting writes as an error:** those are normal acknowledgements echoing the command in bytes `14-15` (CAM receives them too).
- **Capping HID writes at 64 bytes:** broke Control Hub's 76-byte static color ("packet too large"). Output report length comes from the HID descriptor.
- **Hooking `WriteFile` to capture CAM:** missed LCD commands because Rust's `cam-core` calls `NtWriteFile` / `NtReadFile` in `ntdll` directly. `tools/capture/` hooks those plus `WinUsb_WritePipe`.
- **Pointing `rea` at the entire CAM install directory:** wasted ~50 minutes parsing 19,245 files in `node_modules`. Target only CAM's own bundles and `index.node`.
- **Memory-bucket flash uploads:** intentionally never attempted; repeated uploads on `1e71:3012` left coolers stuck in bootloader mode until standby power was removed (liquidctl #927).
