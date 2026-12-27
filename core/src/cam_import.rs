//! Builds a `camless.toml` from the profiles NZXT CAM is currently using.
//!
//! CAM keeps its state as JSON in `%APPDATA%\NZXT CAM\DataStorage\latest\user`.
//! The master profile picks a cooling and a lighting profile; cooling curves are in
//! `coolingController.json`, per-channel lighting in `lightingV2Store.json`, the LCD and
//! the lighting of older devices in `lightingController.json`.
//!
//! CAM names devices by a unique id that starts with its model (`KrakenEliteV2-…`,
//! `ControlHub-…`); `DEVICES` maps those to camless device ids and channel names.
//!
//! Sources: the files and the code of an installed CAM, and the ids `KrakenPlus-…` and
//! `smartdevice3-…` from the import of someone with a Kraken Plus `3014` and an RGB & Fan
//! Controller `2011` (#129). Nobody has run the import for those two with their channels
//! yet: the Kraken Plus is taken to have the Elite V2's, and the `smartdevice3` those of
//! a Smart Device V2 (`smartdevice2f401-…`), which CAM calls `channel 1` and on.

use anyhow::{Context, Result};
use crate::config::{Config, CurveSpec, Fan, Fixed, Graph, Lcd, LcdMode};
use crate::lighting::{Effect, Light, Speed};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The model CAM's unique id starts with, the camless device id, and channel maps: CAM cooling
/// channel → camless fan, CAM LED channel index → camless light.
struct CamDevice {
    model: &'static str,
    id: &'static str,
    fan: fn(&str) -> Option<String>,
    light: fn(usize) -> Option<String>,
    lcd: bool,
}

/// A Kraken's pump and fan in CAM's current device layer.
fn kraken_fan(ch: &str) -> Option<String> {
    match ch {
        "cooler_pump" => Some("pump".into()),
        "cooler_fan_1" => Some("fan".into()),
        _ => None,
    }
}

/// CAM's channel 0 is the pump ring and 1 the RGB header, as on the device.
fn kraken_light(ch: usize) -> Option<String> {
    ["ring", "rgb"].get(ch).map(|s| s.to_string())
}

/// The number in the `channel 1` that CAM's older device layer uses for fans and lights.
fn old_channel(ch: &str) -> Option<usize> {
    ch.strip_prefix("channel ")?.parse().ok()
}

const DEVICES: &[CamDevice] = &[
    CamDevice {
        model: "KrakenEliteV2",
        id: "kraken-elite-v2",
        fan: kraken_fan,
        light: kraken_light,
        lcd: true,
    },
    CamDevice { model: "KrakenPlus", id: "kraken-plus-2024", fan: kraken_fan, light: kraken_light, lcd: true },
    CamDevice {
        model: "smartdevice3",
        id: "rgb-fan-controller-6",
        fan: |ch| old_channel(ch).filter(|n| (1..=3).contains(n)).map(|n| format!("fan{n}")),
        light: |ch| (ch < 6).then(|| format!("led{}", ch + 1)),
        lcd: false,
    },
    CamDevice {
        model: "ControlHub",
        id: "control-hub",
        fan: |ch| {
            let n: usize = ch.strip_prefix("fan_cooling_")?.parse().ok()?;
            (1..=5).contains(&n).then(|| format!("fan{n}"))
        },
        light: |ch| (ch < 5).then(|| format!("led{}", ch + 1)),
        lcd: false,
    },
];

/// The part of a unique id without the numbers of the one device, which notes leave out
/// because people post them.
fn model(uid: &str) -> &str {
    uid.split('-').next().unwrap_or(uid)
}

/// By the whole model name: CAM also has a `KrakenPlusV3` and a `ControlHubLite`.
fn device(uid: &str) -> Option<&'static CamDevice> {
    DEVICES.iter().find(|d| d.model == model(uid))
}

/// CAM's state folder. CAM runs on Windows only; on Linux this is where its Electron
/// shell would keep it, for a copy of the Windows folder.
pub fn default_dir() -> PathBuf {
    crate::config::app_config_dir().join("NZXT CAM").join("DataStorage").join("latest").join("user")
}

fn read(dir: &Path, name: &str) -> Result<Value> {
    let p = dir.join(name);
    let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
    Ok(serde_json::from_str(&text)?)
}

pub struct Imported {
    pub config: Config,
    pub notes: Vec<String>,
}

pub fn import(dir: &Path) -> Result<Imported> {
    let master = read(dir, "masterProfileController.json")?;
    let cooling = read(dir, "coolingController.json")?;
    let lighting = read(dir, "lightingV2Store.json")?;
    let lighting_v1 = read(dir, "lightingController.json").ok();
    let mut notes = Vec::new();

    let active_master = master["activeProfileId"].as_str().unwrap_or_default();
    let master_profile = master["profiles"].as_array().and_then(|ps| ps.iter().find(|p| p["id"] == active_master));
    let cooling_id = master_profile
        .and_then(|p| p["coolingProfileId"].as_str())
        .or(cooling["activeProfileId"].as_str())
        .unwrap_or("DEFAULT")
        .to_string();
    let lighting_id = master_profile.and_then(|p| p["lightingProfileId"].as_str()).unwrap_or("DEFAULT").to_string();

    let mut cfg = Config::default();

    let nicknames = cooling["channelSettings"].as_array().cloned().unwrap_or_default();
    let nickname = |uid: &str, ch: &str| -> String {
        nicknames
            .iter()
            .find(|c| c["deviceIdentifier"]["uniqueId"] == uid && c["channelName"] == ch)
            .and_then(|c| c["nickname"].as_str())
            .unwrap_or_default()
            .to_string()
    };

    let profile = cooling["profiles"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["id"] == cooling_id.as_str()))
        .with_context(|| format!("cooling profile {cooling_id} not found"))?;
    let channels = profile["channelSettings"].as_array().cloned().unwrap_or_default();
    // CAM's Liquid is the cooler's, which other devices' fans can follow too.
    let cooler = channels
        .iter()
        .find_map(|ch| device(ch["deviceIdentifier"]["uniqueId"].as_str()?).filter(|d| d.lcd))
        .map_or("kraken-elite-v2", |d| d.id);
    for ch in &channels {
        let uid = ch["deviceIdentifier"]["uniqueId"].as_str().unwrap_or_default();
        let name = ch["channelName"].as_str().unwrap_or_default();
        let Some(dev) = device(uid) else {
            notes.push(format!("{}: the import does not know this device yet, skipped", model(uid)));
            continue;
        };
        let Some(fan) = (dev.fan)(name) else {
            notes.push(format!("{} {name}: unknown channel, skipped", model(uid)));
            continue;
        };
        let liquid = format!("{}.liquid", if dev.lcd { dev.id } else { cooler });
        let Some(curve) = curve_from_cam(&ch["mode"], &liquid) else {
            notes.push(format!("{} {name}: mode {} not understood, skipped", model(uid), ch["mode"]["type"]));
            continue;
        };
        if let Some(preset @ ("Silent" | "Performance")) = ch["mode"]["type"].as_str() {
            notes.push(format!("CAM keeps no points for its {preset} preset, so these fans get camless's own {preset}"));
        }
        let curve = add_curve(&mut cfg.curves, curve);
        let mut f = Fan::new(&format!("{}/{fan}", dev.id));
        f.name = nickname(uid, name);
        f.curve = Some(curve);
        cfg.fans.push(f);
    }
    cfg.fans.sort_by(|a, b| a.channel.cmp(&b.channel));

    if let Some(map) = lighting["ledChannelMap"].as_object() {
        let prefix = format!("{lighting_id}#");
        let mut entries: Vec<(&String, &Value)> = map.iter().filter(|(k, _)| k.starts_with(&prefix)).collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        for (key, v) in entries {
            let mut parts = key.split('#').skip(1);
            let (uid, channel) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
            let Some(light) = device(uid).zip(channel.parse().ok()).and_then(|(d, c)| Some(format!("{}/{}", d.id, (d.light)(c)?)))
            else {
                notes.push(format!("{} LED channel {channel}: no camless light for it, skipped", model(uid)));
                continue;
            };
            add_light(&mut cfg, &mut notes, &light, &v["selectedMode"], &v["brightness"]);
        }
    }
    let old_lights = lighting_v1
        .as_ref()
        .and_then(|l| l["profiles"].as_array()?.iter().find(|p| p["id"] == lighting_id.as_str())?["channelSettings"].as_array())
        .map_or(&[][..], |c| c);
    for c in old_lights.iter().filter(|c| c["mode"]["name"] == "LEDMode") {
        let uid = c["deviceUniqueId"].as_str().unwrap_or_default();
        let name = c["channelName"].as_str().unwrap_or_default();
        let Some(dev) = device(uid) else { continue };
        // CAM's `all` stands for the channels together. CAM drops it when it moves a device
        // to its newer files, and keeps each channel's own entry.
        if name == "all" {
            if !old_lights.iter().any(|o| o["deviceUniqueId"] == uid && o["channelName"] != "all") {
                notes.push(format!("{}: CAM has one light setting for all channels, skipped", dev.id));
            }
            continue;
        }
        let Some(light) = old_channel(name).and_then(|n| (dev.light)(n.checked_sub(1)?)) else {
            notes.push(format!("{} LED {name}: no camless light for it, skipped", model(uid)));
            continue;
        };
        let light = format!("{}/{light}", dev.id);
        if !cfg.lights.iter().any(|l| l.channel == light) {
            add_light(&mut cfg, &mut notes, &light, &mode_from_old(&c["mode"]), &c["brightness"]);
        }
    }

    let lcd = lighting_v1.as_ref().and_then(|l| {
        let id = l["activeProfileId"].as_str()?;
        let p = l["profiles"].as_array()?.iter().find(|p| p["id"] == id)?;
        p["channelSettings"].as_array()?.iter().find_map(|c| {
            let dev = device(c["deviceUniqueId"].as_str()?).filter(|d| d.lcd)?;
            (c["channelName"] == "LCD Display").then_some((dev, c))
        })
    });
    if let Some((dev, c)) = lcd {
        let brightness = (c["brightness"].as_f64().unwrap_or(1.0) * 100.0).round().clamp(0.0, 100.0) as u8;
        let url = ["activeUrl", "customUrl"]
            .iter()
            .filter_map(|k| c["mode"][k].as_str())
            .find(|u| u.starts_with("http://") || u.starts_with("https://"))
            .unwrap_or_default()
            .to_string();
        let name = c["mode"]["name"].as_str().unwrap_or_default();
        let mode = match name {
            "WebIntegration" if !url.is_empty() => {
                notes.push(format!("{}: CAM shows the web page {url}", dev.id));
                LcdMode::Web
            }
            _ => {
                notes.push(format!("{}: CAM mode {name:?} has no camless equivalent yet, using the liquid screen", dev.id));
                LcdMode::Liquid
            }
        };
        let url = if mode == LcdMode::Web { url } else { String::new() };
        cfg.lcds.push(Lcd { device: dev.id.into(), mode, brightness, orientation: 0.0, url, fps: 10, autostart: false });
    }

    cfg.validate()?;
    let mut unique = Vec::new();
    for n in notes {
        if !unique.contains(&n) {
            unique.push(n);
        }
    }
    Ok(Imported { config: cfg, notes: unique })
}

fn add_light(cfg: &mut Config, notes: &mut Vec<String>, light: &str, mode: &Value, brightness: &Value) {
    match light_from_cam(light, mode, brightness.as_f64().unwrap_or(1.0)) {
        // One light CAM stored with too few colors should not lose the rest of the import.
        Some(l) => match l.to_lighting() {
            Ok(_) => cfg.lights.push(l),
            Err(e) => notes.push(format!("{light}: {e:#}, skipped")),
        },
        None => notes.push(format!("{light}: effect {} not supported, skipped", mode["effect"])),
    }
}

/// A mode from CAM's older lighting file as its newer one has it, the way CAM's own
/// migration of the Kraken Z3 converts it. Its `Custom` modes have a color for each LED.
fn mode_from_old(mode: &Value) -> Value {
    let colors: Vec<Value> = mode["ledRgbs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| u32::from_str_radix(c.as_str()?.trim_start_matches('#'), 16).ok())
        .map(|c| json!({ "r": c >> 16 & 0xff, "g": c >> 8 & 0xff, "b": c & 0xff }))
        .collect();
    let name = mode["modeName"].as_str().unwrap_or_default();
    let effect = if mode["modeGroup"] == "Custom" { format!("Custom {name}") } else { name.to_string() };
    let backward = mode["direction"] == "backward";
    json!({
        "effect": effect,
        "colors": colors,
        "speed": mode["speed"],
        "direction": if backward { "Backwards" } else { "Forwards" },
    })
}

/// camless's Silent and Performance for a sensor, the same points as `presets` in
/// `gui/ui/store.js`, so the window shows them by those names.
fn preset(name: &str, liquid: bool) -> Option<&'static [(f32, u8)]> {
    Some(match (name, liquid) {
        ("Silent", true) => &[(25.0, 25), (30.0, 30), (35.0, 40), (40.0, 60), (45.0, 80), (50.0, 100)],
        ("Performance", true) => &[(25.0, 40), (30.0, 50), (35.0, 65), (40.0, 85), (45.0, 100)],
        ("Silent", false) => &[(30.0, 25), (50.0, 30), (65.0, 45), (75.0, 70), (85.0, 100)],
        ("Performance", false) => &[(30.0, 40), (50.0, 50), (65.0, 70), (75.0, 90), (80.0, 100)],
        _ => return None,
    })
}

/// Adds `curve` unless an identical one is there, and returns the name it goes by.
fn add_curve(curves: &mut Vec<CurveSpec>, mut curve: CurveSpec) -> String {
    let base = curve.name().to_string();
    for c in curves.iter() {
        let mut named = curve.clone();
        named.set_name(c.name().to_string());
        if named == *c {
            return c.name().to_string();
        }
    }
    let mut name = base.clone();
    let mut n = 2;
    while curves.iter().any(|c| c.name() == name) {
        name = format!("{base} {n}");
        n += 1;
    }
    curve.set_name(name.clone());
    curves.push(curve);
    name
}

/// `liquid` is the sensor CAM's Liquid stands for.
fn curve_from_cam(mode: &Value, liquid: &str) -> Option<CurveSpec> {
    let fixed = |duty: u8| CurveSpec::Fixed(Fixed { name: format!("Fixed {duty} %"), duty });
    let kind = mode["type"].as_str()?;
    if kind == "Fixed" {
        return Some(fixed(mode["fixedFanPercentage"].as_u64()?.min(100) as u8));
    }
    let (name, sensor) = match mode["temperatureOption"].as_str() {
        Some("GPU") => ("GPU", "gpu.temp"),
        Some("Liquid") => ("Liquid", liquid),
        _ => ("CPU", "cpu.temp"),
    };
    if let Some(points) = preset(kind, sensor == liquid) {
        return Some(CurveSpec::Graph(Graph {
            name: format!("{name} {kind}"),
            sensor: sensor.into(),
            points: points.to_vec(),
            hysteresis: 0.0,
            response_up: 2.0,
            response_down: 10.0,
        }));
    }
    let points: Vec<(f32, u8)> = mode["customThresholds"]
        .as_array()?
        .iter()
        .filter_map(|p| Some((p["temperature"].as_f64()? as f32, p["fanPercentage"].as_u64()?.min(100) as u8)))
        .collect();
    if points.is_empty() {
        return None;
    }
    // A curve that is flat everywhere is a fixed duty in disguise.
    if points.iter().all(|p| p.1 == points[0].1) {
        return Some(fixed(points[0].1));
    }
    Some(CurveSpec::Graph(Graph {
        name: name.into(),
        sensor: sensor.into(),
        points: simplify(&points),
        hysteresis: 0.0,
        response_up: 2.0,
        response_down: 10.0,
    }))
}

/// Drops points that lie on the line between their neighbours.
fn simplify(curve: &[(f32, u8)]) -> Vec<(f32, u8)> {
    let mut out = vec![curve[0]];
    for i in 1..curve.len() {
        let last = i + 1 == curve.len();
        if last || {
            let (a, b, c) = (out[out.len() - 1], curve[i], curve[i + 1]);
            let expect = a.1 as f32 + (b.0 - a.0) / (c.0 - a.0) * (c.1 as f32 - a.1 as f32);
            (expect - b.1 as f32).abs() > 0.5
        } {
            out.push(curve[i]);
        }
    }
    out
}

/// CAM's colors as CAM shows them, and its brightness slider as the channel's
/// brightness, so the slider in camless starts where CAM's was.
fn light_from_cam(channel: &str, mode: &Value, brightness: f64) -> Option<Light> {
    let scale = |c: &Value| -> Option<String> {
        let ch = |k: &str| (c[k].as_f64().unwrap_or(0.0).round() as u32).min(255);
        Some(format!("{:02x}{:02x}{:02x}", ch("r"), ch("g"), ch("b")))
    };
    let brightness = (brightness * 100.0).round().clamp(0.0, 100.0) as u8;
    let light =
        |mode: &str, colors: Vec<String>| Light { channel: channel.into(), mode: mode.into(), colors, brightness, ..Default::default() };
    let effect = mode["effect"].as_str()?;
    if effect == "Fixed" {
        let c = if mode["color"].is_object() { &mode["color"] } else { &mode["colors"][0] };
        return Some(light("fixed", vec![scale(c)?]));
    }
    if effect == "Off" {
        return Some(light("off", vec![]));
    }
    // CAM names effects in PascalCase: TaiChi is tai-chi. Its other breathing,
    // BreathingFixed, has a color for each LED.
    let e = if effect == "BreathingCycling" { Effect::Breathing } else { Effect::parse(effect)? };
    let colors = mode["colors"].as_array().map(|cs| cs.iter().filter_map(scale).collect()).unwrap_or_default();
    let speed = mode["speed"]
        .as_str()
        .and_then(|s| match s.to_ascii_lowercase().as_str() {
            "slow" => Some(Speed::Slower),
            "fast" => Some(Speed::Faster),
            s => Speed::ALL.into_iter().find(|x| format!("{x:?}").eq_ignore_ascii_case(s)),
        })
        .unwrap_or_default();
    Some(Light {
        speed,
        backward: mode["direction"].as_str().is_some_and(|d| d.starts_with("Backward")),
        ..light(e.name(), colors)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simplify_keeps_corners_only() {
        let c = [(20.0, 25), (25.0, 25), (30.0, 25), (35.0, 30), (40.0, 35), (45.0, 35)];
        assert_eq!(simplify(&c), vec![(20.0, 25), (30.0, 25), (40.0, 35), (45.0, 35)]);
    }

    #[test]
    fn flat_custom_curve_becomes_fixed() {
        let m = json!({"type": "Custom", "temperatureOption": "CPU",
            "customThresholds": [{"temperature": 20, "fanPercentage": 100}, {"temperature": 100, "fanPercentage": 100}]});
        assert_eq!(curve_from_cam(&m, "kraken-elite-v2.liquid"), Some(CurveSpec::Fixed(Fixed { name: "Fixed 100 %".into(), duty: 100 })));
    }

    #[test]
    fn identical_curves_are_shared_and_different_ones_numbered() {
        let graph = |p: u8| {
            curve_from_cam(&json!({"type": "Custom", "temperatureOption": "CPU",
                "customThresholds": [{"temperature": 30, "fanPercentage": 20}, {"temperature": 80, "fanPercentage": p}]}), "kraken-elite-v2.liquid")
            .unwrap()
        };
        let mut curves = Vec::new();
        assert_eq!(add_curve(&mut curves, graph(100)), "CPU");
        assert_eq!(add_curve(&mut curves, graph(100)), "CPU");
        assert_eq!(add_curve(&mut curves, graph(90)), "CPU 2");
        assert_eq!(curves.len(), 2);
    }

    #[test]
    fn channels_map_to_camless_ids() {
        let k = device("KrakenEliteV2-1-2-0").unwrap();
        assert_eq!(((k.fan)("cooler_pump"), (k.light)(1)), (Some("pump".into()), Some("rgb".into())));
        let h = device("ControlHub-1-2-3").unwrap();
        assert_eq!(((h.fan)("fan_cooling_3"), (h.light)(4)), (Some("fan3".into()), Some("led5".into())));
        assert_eq!((h.fan)("fan_cooling_6"), None);
        let c = device("smartdevice3-1-2-3").unwrap();
        assert_eq!(((c.fan)("channel 3"), (c.fan)("channel 4"), (c.light)(5)), (Some("fan3".into()), None, Some("led6".into())));
        // CAM's other models whose names only start the same.
        for uid in ["KrakenPlusV3-1-2-0", "ControlHubLite-1-2-3", "smartdevice2f401-1-2-3", ""] {
            assert!(device(uid).is_none(), "{uid}");
        }
    }

    /// The two devices of #129, in CAM's files as an installed CAM writes them.
    #[test]
    fn a_kraken_plus_and_a_smartdevice3_import() {
        let dir = std::env::temp_dir().join(format!("camless-cam-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (plus, sd3) = ("KrakenPlus-1-2-3", "smartdevice3-1-2-3");
        let cooling = |uid: &str, name: &str, mode: Value| {
            json!({ "deviceIdentifier": { "kind": "uniqueId", "uniqueId": uid }, "channelName": name, "mode": mode })
        };
        let silent = json!({ "type": "Silent", "fixedFanPercentage": 40, "customThresholds": [], "temperatureOption": "Liquid" });
        let light = |name: &str, mode: Value| json!({ "deviceUniqueId": sd3, "channelName": name, "brightness": 0.5, "mode": mode });
        let led = |name: &str, group: &str, speed: &str| {
            json!({ "name": "LEDMode", "modeGroup": group, "modeName": name, "ledRgbs": ["AA00FF"], "speed": speed, "direction": "backward" })
        };
        let files = [
            ("masterProfileController", json!({ "activeProfileId": "M", "profiles": [{ "id": "M", "coolingProfileId": "C", "lightingProfileId": "L" }] })),
            ("coolingController", json!({ "activeProfileId": "C", "channelSettings": [], "profiles": [{ "id": "C", "channelSettings": [
                cooling(sd3, "channel 1", silent.clone()),
                cooling(sd3, "channel 2", json!({ "type": "Fixed", "fixedFanPercentage": 40 })),
                cooling(plus, "cooler_pump", silent),
            ] }] })),
            ("lightingV2Store", json!({ "ledChannelMap": {
                format!("L#{plus}#0"): { "brightness": 1, "selectedMode": { "effect": "BreathingCycling", "speed": "Slow", "colors": [{ "r": 1, "g": 2, "b": 3 }] } },
            } })),
            ("lightingController", json!({ "activeProfileId": "L", "profiles": [{ "id": "L", "channelSettings": [
                light("all", led("Fixed", "Preset", "normal")),
                light("channel 1", led("Fixed", "Preset", "normal")),
                light("channel 2", led("CoveringMarquee", "Preset", "fast")),
                light("channel 3", led("Fixed", "Custom", "normal")),
                { "deviceUniqueId": plus, "channelName": "LCD Display", "brightness": 1,
                  "mode": { "name": "WebIntegration", "activeUrl": "http://127.0.0.1:30640/" } },
            ] }] })),
        ];
        for (name, v) in &files {
            std::fs::write(dir.join(format!("{name}.json")), v.to_string()).unwrap();
        }
        let r = import(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let Imported { config: c, notes } = r.unwrap();

        let fans: Vec<_> = c.fans.iter().map(|f| (f.channel.as_str(), f.curve.as_deref().unwrap())).collect();
        assert_eq!(fans, [
            ("kraken-plus-2024/pump", "Liquid Silent"),
            ("rgb-fan-controller-6/fan1", "Liquid Silent"),
            ("rgb-fan-controller-6/fan2", "Fixed 40 %"),
        ]);
        assert!(c.curves.iter().any(|x| x.sensor() == Some("kraken-plus-2024.liquid")));
        let lights: Vec<_> = c.lights.iter().map(|l| (l.channel.as_str(), l.mode.as_str(), l.speed, l.backward, l.brightness)).collect();
        assert_eq!(lights, [
            ("kraken-plus-2024/ring", "breathing", Speed::Slower, false, 100),
            ("rgb-fan-controller-6/led1", "fixed", Speed::Normal, false, 50),
            ("rgb-fan-controller-6/led2", "covering-marquee", Speed::Faster, true, 50),
        ]);
        assert_eq!(c.lights[1].colors, ["aa00ff"]);
        assert_eq!((c.lcds[0].device.as_str(), c.lcds[0].url.as_str()), ("kraken-plus-2024", "http://127.0.0.1:30640/"));
        assert!(notes.iter().any(|n| n.contains("led3") && n.contains("Custom Fixed")), "{notes:?}");
        assert_eq!(notes.iter().filter(|n| n.contains("Silent")).count(), 1, "{notes:?}");
    }

    #[test]
    fn presets_match_the_window() {
        let js: String = include_str!("../../gui/ui/store.js").split_whitespace().collect();
        for (name, key) in [("Silent", "silent"), ("Performance", "performance")] {
            for liquid in [true, false] {
                let points: Vec<String> = preset(name, liquid).unwrap().iter().map(|(t, d)| format!("[{t},{d}]")).collect();
                assert!(js.contains(&format!("{key}:[{}]", points.join(","))), "{name} {liquid}");
            }
        }
    }

    #[test]
    fn tai_chi_with_colors() {
        let m = json!({"colors": [{"r": 50, "g": 50, "b": 222}, {"r": 255, "g": 255, "b": 255}],
            "speed": "Faster", "direction": "Forwards", "effect": "TaiChi"});
        let l = light_from_cam("kraken-elite-v2/ring", &m, 1.0).unwrap();
        assert_eq!(l.mode, "tai-chi");
        assert_eq!(l.colors, vec!["3232de", "ffffff"]);
        assert_eq!(l.speed, Speed::Faster);
        assert!(l.to_lighting().is_ok());
    }

    #[test]
    fn fixed_uses_single_color_and_brightness() {
        let m = json!({"color": {"r": 170, "g": 0, "b": 255}, "colors": [{"r": 255, "g": 255, "b": 255}],
            "isSingleColor": true, "effect": "Fixed"});
        let l = light_from_cam("control-hub/led1", &m, 0.5).unwrap();
        assert_eq!(l.colors, vec!["aa00ff"]);
        assert_eq!(l.brightness, 50);
        // What the device gets is CAM's color at CAM's brightness, as before.
        assert_eq!(l.to_lighting().unwrap(), crate::lighting::Lighting::Fixed([0x55, 0x00, 0x80]));
        assert_eq!(light_from_cam("control-hub/led1", &m, 1.0).unwrap().brightness, 100);
    }
}
