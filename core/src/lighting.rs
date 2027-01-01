//! Lighting as the config and the GUI describe it. Device drivers turn it into packets.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Slowest,
    Slower,
    #[default]
    Normal,
    Faster,
    Fastest,
}

impl Speed {
    pub const ALL: [Speed; 5] = [Speed::Slowest, Speed::Slower, Speed::Normal, Speed::Faster, Speed::Fastest];

    pub fn index(self) -> usize {
        self as usize
    }
}

/// Animated effects in the NZXT Hue 2 family, which the Kraken and the Control Hub share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Fading,
    SpectrumWave,
    CoveringMarquee,
    Pulse,
    Breathing,
    Candle,
    RainbowFlow,
    SuperRainbow,
    RainbowPulse,
    TaiChi,
    WaterCooler,
}

impl Effect {
    pub const ALL: [Effect; 11] = [
        Effect::Fading,
        Effect::SpectrumWave,
        Effect::CoveringMarquee,
        Effect::Pulse,
        Effect::Breathing,
        Effect::Candle,
        Effect::RainbowFlow,
        Effect::SuperRainbow,
        Effect::RainbowPulse,
        Effect::TaiChi,
        Effect::WaterCooler,
    ];

    /// The config name.
    pub fn name(self) -> &'static str {
        match self {
            Effect::Fading => "fading",
            Effect::SpectrumWave => "spectrum-wave",
            Effect::CoveringMarquee => "covering-marquee",
            Effect::Pulse => "pulse",
            Effect::Breathing => "breathing",
            Effect::Candle => "candle",
            Effect::RainbowFlow => "rainbow-flow",
            Effect::SuperRainbow => "super-rainbow",
            Effect::RainbowPulse => "rainbow-pulse",
            Effect::TaiChi => "tai-chi",
            Effect::WaterCooler => "water-cooler",
        }
    }

    /// The name CAM shows.
    pub fn label(self) -> &'static str {
        match self {
            Effect::Fading => "Fading",
            Effect::SpectrumWave => "Spectrum Wave",
            Effect::CoveringMarquee => "Covering Marquee",
            Effect::Pulse => "Pulse",
            Effect::Breathing => "Breathing",
            Effect::Candle => "Candle",
            Effect::RainbowFlow => "Rainbow Flow",
            Effect::SuperRainbow => "Super Rainbow",
            Effect::RainbowPulse => "Rainbow Pulse",
            Effect::TaiChi => "Tai Chi",
            Effect::WaterCooler => "Water Cooler",
        }
    }

    /// Accepts the config name and CAM's PascalCase name alike.
    pub fn parse(s: &str) -> Option<Effect> {
        let key = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let want = key(s);
        Effect::ALL.into_iter().find(|e| key(e.name()) == want)
    }

    /// How many colors the effect takes, from liquidctl's `_COLOR_MODES`.
    pub fn color_range(self) -> (usize, usize) {
        match self {
            Effect::SpectrumWave | Effect::RainbowFlow | Effect::SuperRainbow | Effect::RainbowPulse => (0, 0),
            Effect::Candle => (1, 1),
            Effect::TaiChi => (1, 2),
            Effect::WaterCooler => (2, 2),
            _ => (1, 8),
        }
    }

    pub fn has_direction(self) -> bool {
        matches!(
            self,
            Effect::SpectrumWave | Effect::CoveringMarquee | Effect::RainbowFlow | Effect::SuperRainbow | Effect::TaiChi
        )
    }

    pub fn has_speed(self) -> bool {
        self != Effect::Candle
    }

    /// Whether camless sends the colors, and so can dim them. The rainbows make their
    /// own colors on the device, and no source has a brightness command for them.
    pub fn takes_colors(self) -> bool {
        self.color_range().1 > 0
    }
}

/// One lighting channel in the config.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Light {
    /// `<device>/<light>`, e.g. `kraken-elite-v2/ring` or `control-hub/led1`.
    pub channel: String,
    /// What camless's window calls the channel; nothing else reads it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// `off`, `fixed`, or an effect name such as `tai-chi`. Left out, camless leaves
    /// the channel as it is and the entry only names it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// RRGGBB.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<String>,
    /// Source for the host-driven temperature effect.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sensor: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub temperatures: Vec<u8>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub speed: Speed,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backward: bool,
    /// 0 to 100 %. camless scales the colors it sends, as no Hue 2 command for
    /// brightness is known. Effects that make their own colors stay at full.
    #[serde(default = "full", skip_serializing_if = "is_full")]
    pub brightness: u8,
}

impl Default for Light {
    fn default() -> Light {
        Light {
            channel: String::new(),
            name: String::new(),
            mode: String::new(),
            colors: Vec::new(),
            sensor: String::new(),
            temperatures: Vec::new(),
            speed: Speed::default(),
            backward: false,
            brightness: FULL,
        }
    }
}

const FULL: u8 = 100;

fn full() -> u8 {
    FULL
}

fn is_full(v: &u8) -> bool {
    *v == FULL
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// A light setting checked and ready for a driver.
#[derive(Clone, Debug, PartialEq)]
pub enum Lighting {
    Off,
    Fixed(Rgb),
    Effect { effect: Effect, colors: Vec<Rgb>, speed: Speed, backward: bool },
}

impl Light {
    /// Whether camless sets this channel, rather than only naming it.
    pub fn managed(&self) -> bool {
        !self.mode.is_empty()
    }

    /// This channel with the brightness of every light, `light_brightness` in the
    /// config, folded into its own: 50 % of 80 % is 40 %.
    pub fn at(&self, all: u8) -> Light {
        let b = (u32::from(self.brightness.min(FULL)) * u32::from(all.min(FULL)) + 50) / 100;
        Light { brightness: b as u8, ..self.clone() }
    }

    /// Linear interpolation in RGB, clamped at both ends. Missing readings go dark.
    pub fn thermal_color(&self, reading: Option<f32>) -> Result<Rgb> {
        let (dev, zone) = self.channel.split_once('/').context("expected device/light")?;
        let model = dev.split('#').next().unwrap_or_default();
        if !matches!(model, "kraken-x3" | "kraken-x3-2014" | "demo-cooler")
            || !matches!(zone, "ring" | "logo" | "rgb")
        {
            bail!("temperature lighting requires a Kraken X3 or demo cooler");
        }
        if !matches!(self.sensor.as_str(), "cpu.temp" | "gpu.temp") && self.sensor.strip_suffix(".liquid") != Some(dev) {
            bail!("select CPU, GPU or this cooler's liquid temperature");
        }
        let p = &self.temperatures;
        if !(2..=8).contains(&p.len()) || p.len() != self.colors.len()
            || p.windows(2).any(|w| w[0] >= w[1]) || p[p.len()-1] > 120 {
            bail!("use 2 to 8 increasing temperatures (0 to 120 C), each with one color");
        }
        let Some(t) = reading.filter(|x| x.is_finite()) else { return Ok([0; 3]) };
        let i = p.partition_point(|&x| (x as f32) < t).clamp(1, p.len() - 1);
        let k = ((t - p[i - 1] as f32) / (p[i] - p[i - 1]) as f32).clamp(0., 1.);
        let a = parse_color(&self.colors[i - 1])?;
        let b = parse_color(&self.colors[i])?;
        let rgb = std::array::from_fn(|j| (a[j] as f32 * (1. - k) + b[j] as f32 * k).round() as u8);
        Ok(dim(rgb, self.brightness))
    }

    /// The setting for a driver, its colors already at the channel's brightness.
    pub fn to_lighting(&self) -> Result<Lighting> {
        if self.brightness > FULL {
            bail!("brightness is 0 to 100");
        }
        let colors = self.colors.iter().map(|c| parse_color(c).map(|c| dim(c, self.brightness))).collect::<Result<Vec<_>>>()?;
        Ok(match self.mode.as_str() {
            "temperature" => Lighting::Fixed(self.thermal_color(None)?),
            "off" => Lighting::Off,
            "fixed" => Lighting::Fixed(*colors.first().context("fixed needs one color")?),
            other => {
                let effect = Effect::parse(other).with_context(|| format!("unknown lighting mode {other:?}"))?;
                let (min, max) = effect.color_range();
                if colors.len() < min {
                    bail!("{} needs at least {min} color(s)", effect.name());
                }
                let colors = colors.into_iter().take(max).collect();
                Lighting::Effect { effect, colors, speed: self.speed, backward: self.backward }
            }
        })
    }
}

/// `c` at `percent` of its brightness, rounded to the nearest step.
pub fn dim(c: Rgb, percent: u8) -> Rgb {
    let p = u32::from(percent.min(FULL));
    c.map(|v| ((u32::from(v) * p + 50) / 100) as u8)
}

pub fn parse_color(s: &str) -> Result<Rgb> {
    let h = s.trim_start_matches('#');
    if h.len() != 6 {
        bail!("color {s:?} is not RRGGBB");
    }
    let v = u32::from_str_radix(h, 16).with_context(|| format!("color {s:?} is not hex"))?;
    Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

pub fn format_color(c: Rgb) -> String {
    format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_and_cam_names() {
        assert_eq!(Effect::parse("tai-chi"), Some(Effect::TaiChi));
        assert_eq!(Effect::parse("TaiChi"), Some(Effect::TaiChi));
        assert_eq!(Effect::parse("SpectrumWave"), Some(Effect::SpectrumWave));
        assert_eq!(Effect::parse("strobe"), None);
    }

    #[test]
    fn effect_colors_are_checked() {
        let l = Light { channel: "x/ring".into(), mode: "water-cooler".into(), colors: vec!["ff0000".into()], ..Default::default() };
        assert!(l.to_lighting().is_err());
        let l = Light { colors: vec!["ff0000".into(), "00ff00".into(), "0000ff".into()], ..l };
        let Lighting::Effect { colors, .. } = l.to_lighting().unwrap() else { panic!() };
        assert_eq!(colors.len(), 2);
    }

    #[test]
    fn brightness_scales_the_colors_sent() {
        assert_eq!(dim([0xff, 0x80, 0x01], 100), [0xff, 0x80, 0x01]);
        assert_eq!(dim([0xff, 0x80, 0x01], 50), [0x80, 0x40, 0x01]);
        assert_eq!(dim([0xff, 0xff, 0xff], 0), [0, 0, 0]);
        assert_eq!(dim([200, 100, 10], 40), [80, 40, 4]);
        let l = Light { channel: "x/led1".into(), mode: "fixed".into(), colors: vec!["ff8000".into()], brightness: 40, ..Default::default() };
        assert_eq!(l.to_lighting().unwrap(), Lighting::Fixed([0x66, 0x33, 0x00]));
        let l = Light { mode: "breathing".into(), colors: vec!["ffffff".into(), "0000ff".into()], brightness: 20, ..l };
        let Lighting::Effect { colors, .. } = l.to_lighting().unwrap() else { panic!() };
        assert_eq!(colors, vec![[0x33, 0x33, 0x33], [0x00, 0x00, 0x33]]);
        let l = Light { brightness: 101, ..l };
        assert!(l.to_lighting().is_err());
    }

    #[test]
    fn brightness_defaults_to_full_and_is_left_out_at_full() {
        assert_eq!(Light::default().brightness, 100);
        let l: Light = toml::from_str("channel = \"x/led1\"\nmode = \"off\"\n").unwrap();
        assert_eq!(l.brightness, 100);
        assert!(!toml::to_string(&l).unwrap().contains("brightness"));
        let l = Light { brightness: 35, ..l };
        let text = toml::to_string(&l).unwrap();
        assert!(text.contains("brightness = 35"));
        assert_eq!(toml::from_str::<Light>(&text).unwrap(), l);
    }

    #[test]
    fn the_brightness_of_every_light_scales_each_channels() {
        let l = Light { channel: "x/led1".into(), mode: "fixed".into(), colors: vec!["ff8000".into()], ..Default::default() };
        assert_eq!(l.at(100), l);
        assert_eq!(l.at(40).brightness, 40);
        assert_eq!(Light { brightness: 50, ..l.clone() }.at(80).brightness, 40);
        assert_eq!(Light { brightness: 33, ..l.clone() }.at(50).brightness, 17);
        assert_eq!(l.at(0).to_lighting().unwrap(), Lighting::Fixed([0, 0, 0]));
        assert_eq!(l.at(40).to_lighting().unwrap(), Lighting::Fixed([0x66, 0x33, 0x00]));
    }

    #[test]
    fn only_effects_with_colors_take_brightness() {
        assert!(Effect::Breathing.takes_colors());
        assert!(Effect::Candle.takes_colors());
        assert!(Effect::WaterCooler.takes_colors());
        for e in [Effect::SpectrumWave, Effect::RainbowFlow, Effect::SuperRainbow, Effect::RainbowPulse] {
            assert!(!e.takes_colors());
        }
    }

    #[test]
    fn colors_round_trip() {
        assert_eq!(parse_color("#3232de").unwrap(), [0x32, 0x32, 0xde]);
        assert_eq!(format_color([0x32, 0x32, 0xde]), "3232de");
        assert!(parse_color("12345").is_err());
    }
}

#[test]
fn temperature_channels_and_sensor_scope() {
    let mut l = Light {
        channel: "kraken-x3-2014#2/logo".into(),
        mode: "temperature".into(),
        sensor: "kraken-x3-2014#2.liquid".into(),
        temperatures: vec![20, 80],
        colors: vec!["000000".into(), "ffffff".into()],
        ..Default::default()
    };
    assert!(l.to_lighting().is_ok());
    l.sensor = "kraken-x3-2014.liquid".into();
    assert!(l.to_lighting().is_err());
    l.sensor = "gpu.temp".into();
    l.channel = "control-hub/led1".into();
    assert!(l.to_lighting().is_err());
    l.channel = "kraken-x3/rgb".into();
    l.temperatures[1] = 121;
    assert!(l.to_lighting().is_err());
    l.temperatures[1] = 80;
    assert!(l.to_lighting().is_ok());
    l.colors[1] = "zzzzzz".into();
    assert!(l.to_lighting().is_err());
}

#[test]
fn thermal_rgb_endpoints_dim_and_validation() {
    let mut l = Light {
        channel: "kraken-x3-2014/ring".into(),
        mode: "temperature".into(),
        sensor: "kraken-x3-2014.liquid".into(),
        temperatures: vec![25, 35, 45],
        colors: vec!["0000ff".into(), "00ff00".into(), "ff0000".into()],
        ..Default::default()
    };
    assert_eq!(l.thermal_color(Some(10.)).unwrap(), [0,0,255]);
    assert_eq!(l.thermal_color(Some(30.)).unwrap(), [0,128,128]);
    assert_eq!(l.thermal_color(Some(35.)).unwrap(), [0,255,0]);
    assert_eq!(l.at(50).thermal_color(Some(60.)).unwrap(), [128,0,0]);
    assert_eq!(l.thermal_color(Some(f32::NAN)).unwrap(), [0;3]);
    l.temperatures[1] = 25;
    assert!(l.to_lighting().is_err());
    l.temperatures[1] = 30;
    l.sensor = "cpu.load".into();
    assert!(l.to_lighting().is_err());
    l.sensor = "gpu.temp".into();
    l.colors.pop();
    assert!(l.to_lighting().is_err());
}
