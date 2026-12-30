//! The liquid temperature as a picture, for a cooler that cannot go back to its own
//! liquid screen after it was sent one (the Kraken Plus 2024). It looks like the
//! preview in the app (`liquidScreen` in `gui/ui/kraken-draw.js`).
//!
//! The characters are drawn as strokes, so no font is needed. A character's box is 1
//! high and `WIDTH` wide, with y going down.

/// The gauge goes from 20 to 60 °C, and red from 50 °C.
const COLDEST: f32 = 20.0;
const HOTTEST: f32 = 60.0;
const HOT: f32 = 50.0;

const WHITE: [f32; 3] = [255.0, 255.0, 255.0];
const RED: [f32; 3] = [255.0, 90.0, 78.0];
const WIDTH: f32 = 0.56;
/// Between two characters.
const GAP: f32 = 0.24;

#[derive(Clone, Copy)]
enum Stroke {
    Line([f32; 4]),
    /// Center, radius, start and length in degrees, clockwise from the right.
    Arc([f32; 5]),
}
use Stroke::{Arc, Line};

impl Stroke {
    fn distance(self, x: f32, y: f32) -> f32 {
        match self {
            Line([ax, ay, bx, by]) => {
                let (dx, dy) = (bx - ax, by - ay);
                let length = dx * dx + dy * dy;
                let t = if length > 0.0 { (((x - ax) * dx + (y - ay) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
                (x - ax - t * dx).hypot(y - ay - t * dy)
            }
            Arc([cx, cy, r, start, sweep]) => {
                let (dx, dy) = (x - cx, y - cy);
                if (dy.atan2(dx).to_degrees() - start).rem_euclid(360.0) <= sweep {
                    return (dx.hypot(dy) - r).abs();
                }
                let end = |deg: f32| {
                    let (sin, cos) = deg.to_radians().sin_cos();
                    (dx - r * cos).hypot(dy - r * sin)
                };
                end(start).min(end(start + sweep))
            }
        }
    }

    fn placed(self, left: f32, top: f32, height: f32) -> Stroke {
        match self {
            Line([ax, ay, bx, by]) => Line([left + ax * height, top + ay * height, left + bx * height, top + by * height]),
            Arc([cx, cy, r, start, sweep]) => Arc([left + cx * height, top + cy * height, r * height, start, sweep]),
        }
    }
}

fn strokes(c: char) -> &'static [Stroke] {
    match c {
        '0' => &[Arc([0.28, 0.28, 0.28, 180.0, 180.0]), Line([0.56, 0.28, 0.56, 0.72]), Arc([0.28, 0.72, 0.28, 0.0, 180.0]), Line([0.0, 0.72, 0.0, 0.28])],
        '1' => &[Line([0.1, 0.2, 0.34, 0.0]), Line([0.34, 0.0, 0.34, 1.0])],
        '2' => &[Arc([0.28, 0.28, 0.28, 180.0, 225.0]), Line([0.478, 0.478, 0.0, 1.0]), Line([0.0, 1.0, 0.56, 1.0])],
        '3' => &[Arc([0.27, 0.235, 0.235, 205.0, 245.0]), Arc([0.27, 0.735, 0.265, 270.0, 245.0])],
        '4' => &[Line([0.42, 0.0, 0.0, 0.7]), Line([0.0, 0.7, 0.58, 0.7]), Line([0.42, 0.0, 0.42, 1.0])],
        '5' => &[Line([0.5, 0.0, 0.09, 0.0]), Line([0.09, 0.0, 0.065, 0.505]), Arc([0.27, 0.71, 0.29, 225.0, 290.0])],
        '6' => &[Line([0.42, 0.0, 0.046, 0.566]), Arc([0.28, 0.72, 0.28, 0.0, 360.0])],
        '7' => &[Line([0.0, 0.0, 0.54, 0.0]), Line([0.54, 0.0, 0.18, 1.0])],
        '8' => &[Arc([0.28, 0.235, 0.235, 0.0, 360.0]), Arc([0.28, 0.735, 0.265, 0.0, 360.0])],
        '9' => &[Line([0.14, 1.0, 0.514, 0.434]), Arc([0.28, 0.28, 0.28, 0.0, 360.0])],
        '-' => &[Line([0.06, 0.52, 0.5, 0.52])],
        '.' => &[Line([0.06, 1.0, 0.06, 1.0])],
        '°' => &[Arc([0.14, 0.14, 0.14, 0.0, 360.0])],
        'C' => &[Arc([0.34, 0.34, 0.34, 180.0, 140.0]), Line([0.0, 0.34, 0.0, 0.66]), Arc([0.34, 0.66, 0.34, 40.0, 140.0])],
        'L' => &[Line([0.0, 0.0, 0.0, 1.0]), Line([0.0, 1.0, 0.5, 1.0])],
        'i' => &[Line([0.0, 0.36, 0.0, 1.0]), Line([0.0, 0.06, 0.0, 0.06])],
        'q' => &[Arc([0.28, 0.68, 0.32, 0.0, 360.0]), Line([0.6, 0.36, 0.6, 1.3])],
        'u' => &[Line([0.0, 0.36, 0.0, 0.74]), Arc([0.26, 0.74, 0.26, 0.0, 180.0]), Line([0.52, 0.36, 0.52, 1.0])],
        'd' => &[Arc([0.28, 0.68, 0.32, 0.0, 360.0]), Line([0.6, 0.0, 0.6, 1.0])],
        _ => &[],
    }
}

/// How far the next character starts, for the ones that are not a digit wide.
fn advance(c: char) -> f32 {
    GAP + match c {
        '.' => 0.12,
        '°' => 0.28,
        'C' | 'q' | 'd' => 0.6,
        'L' => 0.5,
        'i' => 0.0,
        _ => WIDTH,
    }
}

fn width(text: &str) -> f32 {
    text.chars().map(advance).sum::<f32>() - GAP
}

struct Canvas {
    side: usize,
    light: Vec<[f32; 3]>,
}

impl Canvas {
    /// `thick` is the width of the strokes. Overlapping strokes are one shape.
    fn draw(&mut self, strokes: &[Stroke], thick: f32, color: [f32; 3], opacity: f32) {
        for (i, pixel) in self.light.iter_mut().enumerate() {
            let (x, y) = ((i % self.side) as f32 + 0.5, (i / self.side) as f32 + 0.5);
            let distance = strokes.iter().map(|s| s.distance(x, y)).fold(f32::MAX, f32::min);
            let cover = (thick / 2.0 - distance + 0.5).clamp(0.0, 1.0) * opacity;
            for (p, c) in pixel.iter_mut().zip(color) {
                *p += (c - *p) * cover;
            }
        }
    }

    fn text(&mut self, text: &str, [left, top, height]: [f32; 3], thick: f32, color: [f32; 3], opacity: f32) {
        let mut x = left;
        let mut all = Vec::new();
        for c in text.chars() {
            all.extend(strokes(c).iter().map(|s| s.placed(x, top, height)));
            x += advance(c) * height;
        }
        self.draw(&all, thick, color, opacity);
    }
}

/// `side` × `side` RGB565 pixels, for a round screen. Without a reading, two dashes.
pub fn draw(side: u16, liquid: Option<f32>) -> Vec<u16> {
    let liquid = liquid.filter(|t| t.is_finite()).map(|t| (t.clamp(0.0, 99.9) * 10.0).round() / 10.0);
    let side = usize::from(side);
    let r = side as f32 / 2.0;
    let mut c = Canvas { side, light: vec![[0.0; 3]; side * side] };
    let gauge = |share: f32| [Arc([r, r, r * 0.84, 135.0, 270.0 * share])];
    c.draw(&gauge(1.0), r * 0.04, WHITE, 0.16);

    let (big, small) = (r * 0.46, r * 0.15);
    let top = r * 0.74;
    match liquid {
        None => c.text("--", [r - width("--") * big / 2.0, top, big], r * 0.075, WHITE, 1.0),
        Some(t) => {
            let share = ((t - COLDEST) / (HOTTEST - COLDEST)).clamp(0.0, 1.0);
            if share > 0.0 {
                c.draw(&gauge(share), r * 0.04, if t >= HOT { RED } else { WHITE }, 1.0);
            }
            let tenths = (t * 10.0).round() as u32;
            let (whole, tenth) = ((tenths / 10).to_string(), format!(".{}", tenths % 10));
            let side_width = width("°C").max(width(&tenth)) * small;
            let gap = r * 0.11;
            let left = r - (width(&whole) * big + gap + side_width) / 2.0;
            let right = left + width(&whole) * big + gap;
            c.text(&whole, [left, top, big], r * 0.075, WHITE, 1.0);
            c.text("°C", [right, top, small], r * 0.028, WHITE, 1.0);
            c.text(&tenth, [right, top + big - small, small], r * 0.028, WHITE, 1.0);
        }
    }
    let label = r * 0.1;
    c.text("Liquid", [r - width("Liquid") * label / 2.0, r * 1.42, label], r * 0.02, WHITE, 0.62);

    c.light.iter().map(|&[r, g, b]| crate::q565::rgb565(r.round() as u8, g.round() as u8, b.round() as u8)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 240;

    fn lit(pixels: &[u16]) -> usize {
        pixels.iter().filter(|&&p| p != 0).count()
    }

    #[test]
    fn every_temperature_is_drawn_inside_the_round_screen() {
        let outside = |i: usize| {
            let (x, y) = ((i % SIDE) as f32 + 0.5 - 120.0, (i / SIDE) as f32 + 0.5 - 120.0);
            x.hypot(y) > 0.9 * 120.0
        };
        for t in [None, Some(f32::NAN), Some(-5.0), Some(8.8), Some(34.9), Some(88.8), Some(140.0)] {
            let p = draw(SIDE as u16, t);
            assert_eq!(p.len(), SIDE * SIDE);
            assert!(p.iter().enumerate().all(|(i, &p)| p == 0 || !outside(i)), "{t:?}");
            // The number is there, between the gauge and the label.
            assert!(lit(&p[90 * SIDE + 40..91 * SIDE - 40]) + lit(&p[115 * SIDE + 40..116 * SIDE - 40]) > 4, "{t:?}");
        }
        assert_eq!(draw(SIDE as u16, Some(f32::NAN)), draw(SIDE as u16, None));
    }

    #[test]
    fn the_picture_follows_the_temperature() {
        let at = |t| draw(SIDE as u16, Some(t));
        assert_eq!(at(31.44), at(31.4));
        assert_ne!(at(31.4), at(31.5));
        // 29.96 is shown as 30.0, not as 29.10.
        assert_eq!(at(29.96), at(30.0));
        // Every digit looks different.
        let digits: Vec<_> = (0..10).map(|d| at(d as f32)).collect();
        for (i, d) in digits.iter().enumerate() {
            assert!(!digits[..i].contains(d), "{i}");
        }
        let red = |p: &[u16]| p.iter().filter(|&&p| p == crate::q565::rgb565(255, 90, 78)).count();
        assert_eq!(red(&at(49.9)), 0);
        assert!(red(&at(50.0)) > 500);
    }

    /// `CAMLESS_FACE=<folder> cargo test liquid_face` writes the pictures there.
    #[test]
    fn save_pictures() {
        let Some(dir) = std::env::var_os("CAMLESS_FACE").map(std::path::PathBuf::from) else { return };
        for (name, t) in [("none", None), ("a", Some(23.4)), ("b", Some(31.6)), ("c", Some(47.8)), ("d", Some(50.9)), ("e", Some(9.2))] {
            let rgb: Vec<u8> = draw(SIDE as u16, t).iter().flat_map(|&p| crate::q565::rgb888(p)).collect();
            let mut e = png::Encoder::new(std::fs::File::create(dir.join(format!("{name}.png"))).unwrap(), SIDE as u32, SIDE as u32);
            e.set_color(png::ColorType::Rgb);
            e.write_header().unwrap().write_image_data(&rgb).unwrap();
        }
    }
}
