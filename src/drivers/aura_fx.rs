use camless_core::lighting::{dim, Effect, Lighting, Rgb};
use std::f32::consts::{PI, TAU};

fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 * (1. - k) + b[i] as f32 * k).round() as u8)
}
fn scale(a: Rgb, k: f32) -> Rgb {
    mix([0; 3], a, k.clamp(0., 1.))
}
fn hue(h: f32) -> Rgb {
    let h = h.rem_euclid(360.) / 60.;
    [0., 4., 2.]
        .map(|shift| ((((h + shift) % 6. - 3.).abs() - 1.).clamp(0., 1.) * 255.).round() as u8)
}
fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// Same time base and palette order as the Lighting preview. A one-pixel
/// analog header samples the animation at one point on its path.
pub(super) fn frame(light: &Lighting, n: usize, time: f32, level: u8) -> Vec<Rgb> {
    let (effect, colors, speed, backward) = match light {
        Lighting::Off => return vec![[0; 3]; n],
        Lighting::Fixed(c) => return vec![dim(*c, level); n],
        Lighting::Effect {
            effect,
            colors,
            speed,
            backward,
        } => (*effect, colors, *speed, *backward),
    };
    let t = time * [0.35, 0.6, 1., 1.6, 2.4][speed.index()];
    let dir = if backward && effect.has_direction() {
        -1.
    } else {
        1.
    };
    let pick = |i: usize| {
        colors
            .get(i % colors.len().max(1))
            .copied()
            .unwrap_or([255; 3])
    };
    let a = pick(0);
    let b = colors.get(1).copied().unwrap_or([0; 3]);
    (0..n)
        .map(|i| {
            let u = i as f32 / n as f32;
            let c = match effect {
                Effect::Fading => {
                    let p = t / 3.;
                    let j = p as usize;
                    let stop = |k: usize| {
                        if colors.len() == 1 && k % 2 == 1 {
                            [0; 3]
                        } else {
                            pick(k)
                        }
                    };
                    mix(stop(j), stop(j + 1), smooth((p.fract() - 0.55) / 0.45))
                }
                Effect::SpectrumWave => hue(t * 36. + u * 40. * dir),
                Effect::CoveringMarquee => {
                    let pos = (t * 9.) as usize;
                    let lap = pos / n;
                    let ix = if backward { n - 1 - i } else { i };
                    let j = if ix <= pos % n {
                        lap
                    } else {
                        lap + colors.len().max(2) - 1
                    };
                    if colors.len() == 1 && j % 2 == 1 {
                        [0; 3]
                    } else {
                        pick(j)
                    }
                }
                Effect::Pulse => {
                    let p = t / 1.3;
                    scale(pick(p as usize), (p.fract() * PI).sin().max(0.).powi(3))
                }
                Effect::Breathing => {
                    let p = t / 4.2;
                    scale(pick(p as usize), 0.52 - 0.48 * (p * TAU).cos())
                }
                Effect::Candle => {
                    let j = i as f32;
                    let x = t * 7. + j * 0.9;
                    let w = (x * 0.71 + j).sin() * 0.5
                        + (x * 1.93 + j * 2.1).sin() * 0.3
                        + (x * 4.37 + j * 3.7).sin() * 0.2;
                    scale(mix(a, [255, 140, 40], 0.15), 0.72 + 0.28 * w)
                }
                Effect::RainbowFlow => hue(u * 360. + dir * t * 70.),
                Effect::SuperRainbow => hue(u * 720. + dir * t * 170.),
                Effect::RainbowPulse => {
                    scale(hue(u * 360. + t * 20.), 0.54 - 0.46 * (t * 2.2).cos())
                }
                Effect::TaiChi => mix(a, b, smooth(((u * TAU + dir * t * 1.7).sin() + 0.35) / 0.7)),
                Effect::WaterCooler => {
                    // Keep a moving highlight even on the three-LED onboard group.
                    let span = if n < 6 { n as f32 } else { n as f32 / 3. };
                    let d = (t * 7. - i as f32).rem_euclid(span);
                    mix(scale(a, 0.55), b, (-0.9 * d).exp())
                }
            };
            dim(c, level)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use camless_core::lighting::Speed;
    #[test]
    fn every_effect_moves_on_short_and_long_strips() {
        for effect in Effect::ALL {
            let l = Lighting::Effect {
                effect,
                colors: vec![[255, 0, 0], [0, 0, 255]],
                speed: Speed::Normal,
                backward: false,
            };
            for n in [1, 3, 8, 500] {
                let first = frame(&l, n, 0., 100);
                assert_eq!(first.len(), n);
                assert!(
                    (1..=100).any(|k| frame(&l, n, k as f32 * 0.17, 100) != first),
                    "{effect:?} on {n}"
                );
                assert_eq!(frame(&l, n, 1., 0), vec![[0; 3]; n]);
            }
        }
    }
    #[test]
    fn onboard_is_one_three_pixel_wave() {
        let l = Lighting::Effect {
            effect: Effect::RainbowFlow,
            colors: vec![],
            speed: Speed::Normal,
            backward: false,
        };
        assert_eq!(
            frame(&l, 3, 0., 100),
            vec![[255, 0, 0], [0, 255, 0], [0, 0, 255]]
        );
    }
}
