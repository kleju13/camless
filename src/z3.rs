//! CAM's Z3 format 03 (#62), shared by the offline preview and the web page on Windows.
//! The first 1024 bytes are RGBA palette entries, followed by one index per pixel.
//! Entry zero is transparent in the Z53 capture. Our web renderer composites on black.

use anyhow::{ensure, Result};

pub const SIDE: u16 = 320;
const PIXELS: usize = SIDE as usize * SIDE as usize;
const PALETTE: usize = 256 * 4;

struct Color {
    pixel: u16,
    rgb: [u8; 3],
    count: u32,
}

// Split the widest color range first. Keep exact RGB565 colors when they fit.
// The palette is local to each frame, as in the four captured Z53 images.
fn group(colors: &mut [Color]) -> (u8, usize, &mut [Color]) {
    let mut low = [255; 3];
    let mut high = [0; 3];
    for c in colors.iter() {
        for i in 0..3 {
            low[i] = low[i].min(c.rgb[i]);
            high[i] = high[i].max(c.rgb[i]);
        }
    }
    let ranges = [0, 1, 2].map(|i| high[i] - low[i]);
    let axis = (0..3).max_by_key(|&i| ranges[i]).unwrap();
    (ranges[axis], axis, colors)
}

pub fn encode(pixels: &[u16]) -> Result<Vec<u8>> {
    ensure!(pixels.len() == PIXELS, "expected a 320x320 Z3 image");
    let mut histogram = vec![0u32; 65536];
    for &p in pixels {
        histogram[p as usize] += 1;
    }
    let mut colors: Vec<_> = histogram
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(p, &count)| Color {
            pixel: p as u16,
            rgb: crate::q565::rgb888(p as u16),
            count,
        })
        .collect();
    let mut groups = vec![group(&mut colors)];
    while groups.len() < 255 {
        let widest = (0..groups.len()).max_by_key(|&i| groups[i].0).unwrap();
        if groups[widest].0 == 0 {
            break;
        }
        let (_, axis, colors) = groups.swap_remove(widest);
        let mid = colors.len() / 2;
        colors.select_nth_unstable_by_key(mid, |c| (c.rgb[axis], c.pixel));
        let (a, b) = colors.split_at_mut(mid);
        groups.push(group(a));
        groups.push(group(b));
    }
    let mut data = Vec::with_capacity(PALETTE + PIXELS);
    data.extend_from_slice(&[0; 4]);
    for (i, (_, _, colors)) in groups.into_iter().enumerate() {
        let mut sum = [0u32; 3];
        let mut n = 0;
        for c in colors {
            for (s, v) in sum.iter_mut().zip(c.rgb) {
                *s += c.count * u32::from(v);
            }
            n += c.count;
            histogram[c.pixel as usize] = (i + 1) as u32;
        }
        data.extend(sum.map(|s| ((s + n / 2) / n) as u8));
        data.push(255);
    }
    while data.len() < PALETTE {
        data.extend_from_slice(&[0, 0, 0, 255]);
    }
    data.extend(pixels.iter().map(|&p| histogram[p as usize] as u8));
    Ok(data)
}

pub fn preview(pixels: &[u16]) -> Result<Vec<u8>> {
    let frame = encode(pixels)?;
    let (palette, indices) = frame.split_at(PALETTE);
    Ok(indices
        .iter()
        .flat_map(|&index| {
            let at = usize::from(index) * 4;
            palette[at..at + 3].iter().copied()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::kraken_elite_v2::lcd_bulk_header;

    #[test]
    fn captured_layout_and_opaque_black() {
        let mut pixels = vec![0; PIXELS];
        pixels[0..3].copy_from_slice(&[0xf800, 0x07e0, 0x001f]);
        let frame = encode(&pixels).unwrap();
        assert_eq!(frame.len(), 103424);
        assert_eq!(
            lcd_bulk_header(3, frame.len() as u32),
            [
                0x12, 0xfa, 1, 0xe8, 0xab, 0xcd, 0xef, 0x98, 0x76, 0x54, 0x32, 0x10, 3, 0, 0, 0,
                0x00, 0x94, 1, 0
            ]
        );
        assert_eq!(&frame[..4], &[0; 4]);
        assert!(!frame[PALETTE..].contains(&0));
        let rgb = preview(&pixels).unwrap();
        assert_eq!(&rgb[..12], &[255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0]);
        assert_eq!(rgb.len(), PIXELS * 3);
    }

    #[test]
    fn full_gamut_and_bad_sizes() {
        let pixels: Vec<_> = (0..PIXELS).map(|p| p as u16).collect();
        let data = encode(&pixels).unwrap();
        assert_eq!(data.len(), PALETTE + PIXELS);
        assert!(data[4..PALETTE].chunks_exact(4).all(|c| c[3] == 255));
        assert!(!data[PALETTE..].contains(&0));
        assert!(encode(&pixels[1..]).is_err());
    }
}
