//! Coalesced colors for channels that support fixed RGB. The service owns the HID handle, so it
//! drains this queue between cooling ticks instead of sleeping between writes.
use super::*;
use camless_core::lighting::{Lighting, Rgb};
use std::collections::VecDeque;

pub(super) fn supported(device: &Device, id: &str) -> bool {
    device.lights.iter().any(|l| {
        l.id == id && (l.modes.is_empty() || l.modes.iter().any(|mode| mode == "fixed"))
    })
}

#[derive(Default)]
pub(super) struct Queue {
    pending: VecDeque<(String, Rgb)>,
    smooth: HashMap<String, f32>,
    last: Option<Instant>,
}

impl Queue {
    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn wait(&self) -> Duration {
        let own = self.last.map_or(Duration::ZERO, |t| {
            Duration::from_millis(155).saturating_sub(t.elapsed())
        });
        own.max(drivers::hue2::ready_in())
    }

    // Coalesce in place so a fast sensor cannot starve the other channels.
    pub(super) fn sample(&mut self, cfg: &Config, values: &HashMap<&str, f32>, dt: f32) {
        for l in cfg.lights.iter().filter(|l| l.mode == "temperature") {
            let temp = match values
                .get(l.sensor.as_str())
                .copied()
                .filter(|x| x.is_finite())
            {
                Some(v) => {
                    let old = self.smooth.entry(l.channel.clone()).or_insert(v);
                    *old += (v - *old) * (1. - (-dt / 2.).exp());
                    Some(*old)
                }
                None => {
                    self.smooth.remove(&l.channel);
                    None
                }
            };
            let Ok(rgb) = l.at(cfg.light_brightness).thermal_color(temp) else {
                continue;
            };
            if let Some(item) = self.pending.iter_mut().find(|p| p.0 == l.channel) {
                item.1 = rgb;
            } else {
                self.pending.push_back((l.channel.clone(), rgb));
            }
        }
    }
}

impl Daemon {
    pub(super) fn send_thermal(&mut self) {
        let Some((channel, rgb)) = self.thermal.pending.pop_front() else {
            return;
        };
        let Some((id, light)) = channel.split_once('/') else {
            return;
        };
        let Some(slot) = self.slots.iter_mut().find(|s| s.found.id == id) else {
            return;
        };
        let Some(dev) = slot.dev.as_mut() else { return };
        if !supported(&slot.info, light) {
            return;
        }
        let [r, g, b] = rgb;
        let sent = Light {
            channel: channel.clone(),
            mode: "fixed".into(),
            colors: vec![format!("{r:02x}{g:02x}{b:02x}")],
            ..Default::default()
        };
        if slot.lights_sent.get(light) == Some(&sent) {
            return;
        }
        let result = dev.set_lighting(light, &Lighting::Fixed(rgb));
        self.thermal.last = Some(Instant::now());
        match result {
            Ok(()) => {
                slot.lights_sent.insert(light.to_owned(), sent);
                if self.verbose {
                    println!("temperature {channel} #{r:02x}{g:02x}{b:02x}");
                }
            }
            Err(e) => self.log(&format!("temperature {channel}: {e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coalesces_without_starving_and_goes_dark_on_sensor_loss() {
        let mut cfg = Config::default();
        for name in ["ring", "logo", "rgb"] {
            cfg.lights.push(Light {
                channel: format!("kraken-x3-2014/{name}"),
                mode: "temperature".into(),
                sensor: "cpu.temp".into(),
                temperatures: vec![20, 80],
                colors: vec!["0000ff".into(), "ff0000".into()],
                ..Default::default()
            });
        }
        let mut q = Queue::default();
        q.sample(&cfg, &HashMap::from([("cpu.temp", 20.)]), 1.);
        assert_eq!(q.pending.pop_front().unwrap().1, [0, 0, 255]);
        q.sample(&cfg, &HashMap::from([("cpu.temp", 80.)]), 1.);
        assert_eq!(q.pending.len(), 3);
        assert!(q.pending[0].0.ends_with("/logo"));
        assert!(q.pending[0].1[0] > 0 && q.pending[0].1[0] < 255);
        q.sample(&cfg, &HashMap::new(), 1.);
        assert!(q.pending.iter().all(|p| p.1 == [0; 3]));
    }
}
