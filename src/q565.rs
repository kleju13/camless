//! Q565, the compressed RGB565 format the Kraken LCD takes for streamed frames.
//!
//! Q565 is QOI adapted to RGB565 (reference implementation: the `q565` crate,
//! seritools/q565). CAM sends every frame this way with image format 0x08; the
//! device accepts raw RGB565 transfers but never shows them.
//!
//! Stream: `q565`, u16 LE width, u16 LE height, ops, then 0xFF. Ops, by tag:
//! - `00iiiiii` the colour array entry `i`;
//! - `01rrggbb` the previous pixel plus a -2..1 difference per channel;
//! - `100ggggg rrrrbbbb` the previous pixel plus a -16..15 green difference, with
//!   red and blue given as -8..7 offsets from that green difference;
//! - `101gggrr bbiiiiii` colour array entry `i` plus a small difference;
//! - `11nnnnnn` the previous pixel repeated n + 1 times (1..62);
//! - `0xFE lo hi` a raw RGB565 pixel.
//! The colour array has 64 entries; a pixel's slot is the sum of its two bytes
//! mod 64. Pixels from the one-byte ops are not added to it.

const OP_DIFF: u8 = 0b0100_0000;
const OP_LUMA: u8 = 0b1000_0000;
const OP_DIFF_INDEXED: u8 = 0b1010_0000;
const OP_RUN: u8 = 0b1100_0000;
const OP_RGB565: u8 = 0xfe;
const OP_END: u8 = 0xff;
const MAX_RUN: usize = 62;
/// Rejects malformed Q565 headers before allocating gigabytes of pixels.
const MAX_PIXELS: usize = 4096 * 4096;

#[inline(always)]
fn slot(pixel: u16) -> usize {
    let [a, b] = pixel.to_le_bytes();
    usize::from(a.wrapping_add(b) & 63)
}

#[inline(always)]
fn split(pixel: u16) -> [u8; 3] {
    [(pixel >> 11) as u8, ((pixel >> 5) & 63) as u8, (pixel & 31) as u8]
}

/// Signed difference of two `bits`-wide channel values, wrapping like the device does.
#[inline(always)]
fn diff(a: u8, b: u8, bits: u32) -> i8 {
    (a.wrapping_sub(b) as i8) << (8 - bits) >> (8 - bits)
}

/// Encodes `pixels` (row-major RGB565) into `out`, reusing its capacity.
pub fn encode_into(width: u16, height: u16, pixels: &[u16], out: &mut Vec<u8>) {
    assert_eq!(pixels.len(), usize::from(width) * usize::from(height), "pixel count does not match the size");
    out.clear();
    out.reserve(pixels.len() / 2 + 9);
    out.extend_from_slice(b"q565");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());

    let mut prev = 0u16;
    let (mut pr, mut pg, mut pb) = (0u8, 0u8, 0u8);
    let mut arr = [0u16; 64];
    let mut arr_r = [0u8; 64];
    let mut arr_g = [0u8; 64];
    let mut arr_b = [0u8; 64];
    let mut i = 0;
    while i < pixels.len() {
        let pixel = pixels[i];
        if pixel == prev {
            let mut run = 1usize;
            while i + run < pixels.len() && pixels[i + run] == prev {
                run += 1;
            }
            i += run;
            while run >= MAX_RUN {
                out.push(OP_RUN | (MAX_RUN as u8 - 1));
                run -= MAX_RUN;
            }
            if run > 0 {
                out.push(OP_RUN | (run as u8 - 1));
            }
            continue;
        }
        i += 1;

        let [r, g, b] = split(pixel);
        let (old_r, old_g, old_b) = (pr, pg, pb);
        prev = pixel;
        (pr, pg, pb) = (r, g, b);
        let s = slot(pixel);
        if arr[s] == pixel {
            out.push(s as u8);
            continue;
        }

        let (dr, dg, db) = (diff(r, old_r, 5), diff(g, old_g, 6), diff(b, old_b, 5));
        if ((dr + 2) as u8) < 4 && ((dg + 2) as u8) < 4 && ((db + 2) as u8) < 4 {
            out.push(OP_DIFF | ((dr + 2) as u8) << 4 | ((dg + 2) as u8) << 2 | (db + 2) as u8);
            continue;
        }
        let (drg, dbg) = (dr - dg, db - dg);
        if ((drg + 8) as u8) < 16 && ((dg + 16) as u8) < 32 && ((dbg + 8) as u8) < 16 {
            out.extend_from_slice(&[OP_LUMA | (dg + 16) as u8, ((drg + 8) as u8) << 4 | (dbg + 8) as u8]);
        } else {
            let mut indexed = None;
            for j in 0..64 {
                let dr = diff(r, arr_r[j], 5);
                if ((dr + 2) as u8) < 4 {
                    let dg = diff(g, arr_g[j], 6);
                    if ((dg + 4) as u8) < 8 {
                        let db = diff(b, arr_b[j], 5);
                        if ((db + 2) as u8) < 4 {
                            indexed = Some([
                                OP_DIFF_INDEXED | ((dg + 4) as u8) << 2 | (dr + 2) as u8,
                                ((db + 2) as u8) << 6 | j as u8,
                            ]);
                            break;
                        }
                    }
                }
            }
            if let Some(op) = indexed {
                out.extend_from_slice(&op);
            } else {
                let [lo, hi] = pixel.to_le_bytes();
                out.extend_from_slice(&[OP_RGB565, lo, hi]);
            }
        }
        arr[s] = pixel;
        arr_r[s] = r;
        arr_g[s] = g;
        arr_b[s] = b;
    }
    out.push(OP_END);
}

/// Encodes `pixels` (row-major RGB565) the same way as the reference encoder.
pub fn encode(width: u16, height: u16, pixels: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(width, height, pixels, &mut out);
    out
}

/// One pixel as RGB565, dropping the low bits of each channel.
#[inline(always)]
pub fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3)
}

/// Expand one RGB565 pixel to full-range RGB by repeating the high bits.
#[inline]
pub fn rgb888(p: u16) -> [u8; 3] {
    let (r, g, b) = ((p >> 11) as u8, (p >> 5 & 63) as u8, (p & 31) as u8);
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

/// RGBA bytes to RGB565.
pub fn rgb565_from_rgba(rgba: &[u8]) -> Vec<u16> {
    rgba.chunks_exact(4).map(|px| rgb565(px[0], px[1], px[2])).collect()
}

/// Decodes a Q565 stream into `out`, reusing its capacity.
pub fn decode_into(data: &[u8], out: &mut Vec<u16>) -> Option<(u16, u16)> {
    #[inline(always)]
    fn add(pixel: u16, dr: i8, dg: i8, db: i8) -> u16 {
        let [r, g, b] = split(pixel);
        let (r, g, b) = (r.wrapping_add_signed(dr) & 31, g.wrapping_add_signed(dg) & 63, b.wrapping_add_signed(db) & 31);
        u16::from(r) << 11 | u16::from(g) << 5 | u16::from(b)
    }

    if data.len() < 8 || &data[..4] != b"q565" {
        return None;
    }
    let width = u16::from_le_bytes([data[4], data[5]]);
    let height = u16::from_le_bytes([data[6], data[7]]);
    let expected = usize::from(width) * usize::from(height);
    if expected > MAX_PIXELS {
        return None;
    }
    out.clear();
    out.reserve(expected);
    let mut bytes = data[8..].iter().copied();
    let (mut prev, mut arr) = (0u16, [0u16; 64]);
    loop {
        let op = bytes.next()?;
        let pixel = match op >> 6 {
            0b00 => {
                if out.len() >= expected {
                    return None;
                }
                prev = arr[usize::from(op)];
                out.push(prev);
                continue;
            }
            0b01 => {
                if out.len() >= expected {
                    return None;
                }
                prev = add(prev, (op >> 4 & 3) as i8 - 2, (op >> 2 & 3) as i8 - 2, (op & 3) as i8 - 2);
                out.push(prev);
                continue;
            }
            0b10 => {
                let next = bytes.next()?;
                if op & 0x20 == 0 {
                    let dg = (op & 31) as i8 - 16;
                    add(prev, (next >> 4) as i8 - 8 + dg, dg, (next & 15) as i8 - 8 + dg)
                } else {
                    add(arr[usize::from(next & 63)], (op & 3) as i8 - 2, (op >> 2 & 7) as i8 - 4, (next >> 6) as i8 - 2)
                }
            }
            _ if op == OP_END => break,
            _ if op == OP_RGB565 => u16::from_le_bytes([bytes.next()?, bytes.next()?]),
            _ => {
                let run = usize::from(op & 63) + 1;
                if out.len() + run > expected {
                    return None;
                }
                out.resize(out.len() + run, prev);
                continue;
            }
        };
        if out.len() >= expected {
            return None;
        }
        arr[slot(pixel)] = pixel;
        prev = pixel;
        out.push(pixel);
    }
    (bytes.next().is_none() && out.len() == expected).then_some((width, height))
}

/// The inverse of `encode`, for checking what a screen will show.
pub fn decode(data: &[u8]) -> Option<(u16, u16, Vec<u16>)> {
    let mut out = Vec::new();
    let (w, h) = decode_into(data, &mut out)?;
    Some((w, h, out))
}

/// Rotate the finished image once, before compression. The four presets keep
/// their lossless paths, including no extra pixel copy at zero degrees.
pub fn encode_rotated_into(
    width: u16, height: u16, pixels: &[u16], angle_tenths: u16, scratch: &mut Vec<u16>, out: &mut Vec<u8>,
) {
    if angle_tenths == 0 {
        encode_into(width, height, pixels, out);
    } else if angle_tenths % 900 == 0 {
        let (w, h) = turn_pixels(width, height, pixels, (angle_tenths / 900) as u8, scratch);
        encode_into(w, h, scratch, out);
    } else {
        rotate_pixels(width, height, pixels, angle_tenths, scratch);
        encode_into(width, height, scratch, out);
    }
}

/// Inverse-map pixel centres so the circle stays the same size and no holes
/// appear in the text. Step across each row in fixed point, with 8-bit weights
/// for bilinear sampling. The uncovered corners are outside the round LCD.
fn rotate_pixels(width: u16, height: u16, pixels: &[u16], angle_tenths: u16, out: &mut Vec<u16>) {
    const ONE: i64 = 1 << 16;
    let (w, h) = (usize::from(width), usize::from(height));
    assert_eq!(pixels.len(), w * h);
    out.resize(pixels.len(), 0);
    if pixels.is_empty() {
        return;
    }
    let (sin, cos) = (f64::from(angle_tenths) / 10.0).to_radians().sin_cos();
    let (sin, cos) = ((sin * ONE as f64).round() as i64, (cos * ONE as f64).round() as i64);
    let (max_x, max_y) = (i64::from(width) - 1, i64::from(height) - 1);
    let mut x0 = (max_x * (ONE - cos) - max_y * sin) / 2;
    let mut y0 = (max_y * (ONE - cos) + max_x * sin) / 2;
    for row in out.chunks_exact_mut(w) {
        let (mut sx, mut sy) = (x0, y0);
        for dst in row {
            let (x, y) = (sx, sy);
            sx += cos;
            sy -= sin;
            if x < -ONE / 2 || y < -ONE / 2 || x > max_x * ONE + ONE / 2 || y > max_y * ONE + ONE / 2 {
                *dst = 0;
                continue;
            }
            let (x, y) = (x.clamp(0, max_x * ONE), y.clamp(0, max_y * ONE));
            let (ix, iy) = ((x >> 16) as usize, (y >> 16) as usize);
            let (right, below) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
            let (a, b) = (u32::from(pixels[iy * w + ix]), u32::from(pixels[iy * w + right]));
            let (c, d) = (u32::from(pixels[below * w + ix]), u32::from(pixels[below * w + right]));
            let (fx, fy) = ((x >> 8) as u32 & 255, (y >> 8) as u32 & 255);
            let channel = |shift: u32, mask: u32| {
                let top = ((a >> shift) & mask) * (256 - fx) + ((b >> shift) & mask) * fx;
                let bottom = ((c >> shift) & mask) * (256 - fx) + ((d >> shift) & mask) * fx;
                ((top * (256 - fy) + bottom * fy + 32768) >> 16) as u16
            };
            *dst = channel(11, 31) << 11 | channel(5, 63) << 5 | channel(0, 31);
        }
        x0 += sin;
        y0 += cos;
    }
}

/// Turns raw RGB565 `pixels` clockwise by `turns` quarter turns into `out`,
/// returning the rotated `(width, height)`.
pub fn turn_pixels(width: u16, height: u16, pixels: &[u16], turns: u8, out: &mut Vec<u16>) -> (u16, u16) {
    let (w, h) = (usize::from(width), usize::from(height));
    assert_eq!(pixels.len(), w * h, "pixel count does not match the size");
    let turns = turns & 3;
    out.clear();
    match turns {
        0 => {
            out.extend_from_slice(pixels);
            (width, height)
        }
        2 => {
            out.reserve(pixels.len());
            out.extend(pixels.iter().rev().copied());
            (width, height)
        }
        1 => {
            // 32x32 u16 tiles keep both source and destination blocks in L1 cache.
            const TILE: usize = 32;
            out.resize(pixels.len(), 0);
            for by in (0..w).step_by(TILE) {
                let y_end = (by + TILE).min(w);
                for bx in (0..h).step_by(TILE) {
                    let x_end = (bx + TILE).min(h);
                    for y in by..y_end {
                        let dst = &mut out[y * h..y * h + x_end];
                        for x in bx..x_end {
                            dst[x] = pixels[(h - 1 - x) * w + y];
                        }
                    }
                }
            }
            (height, width)
        }
        _ => {
            const TILE: usize = 32;
            out.resize(pixels.len(), 0);
            for by in (0..w).step_by(TILE) {
                let y_end = (by + TILE).min(w);
                for bx in (0..h).step_by(TILE) {
                    let x_end = (bx + TILE).min(h);
                    for y in by..y_end {
                        let sx = w - 1 - y;
                        let dst = &mut out[y * h..y * h + x_end];
                        for x in bx..x_end {
                            dst[x] = pixels[x * w + sx];
                        }
                    }
                }
            }
            (height, width)
        }
    }
}

/// A frame turned `turns` quarter turns clockwise, for screens whose own rotation
/// setting turns only their built-in display. `None` if `data` is not Q565.
pub fn turn(data: &[u8], turns: u8) -> Option<Vec<u8>> {
    let (width, height, pixels) = decode(data)?;
    let mut rotated = Vec::new();
    let (tw, th) = turn_pixels(width, height, &pixels, turns, &mut rotated);
    Some(encode(tw, th, &rotated))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame CAM sent to the cooler (its white loading screen), captured over USB.
    const CAM_FRAME: &[u8] = include_bytes!("../tests/data/cam_frame_white.q565");

    #[test]
    fn decodes_and_reproduces_a_cam_frame() {
        let (w, h, pixels) = decode(CAM_FRAME).expect("CAM frame decodes");
        assert_eq!((w, h), (640, 640));
        assert_eq!(encode(w, h, &pixels), CAM_FRAME);
    }

    #[test]
    fn round_trips_every_op() {
        // Runs, small and large differences, array hits and raw pixels.
        let mut pixels = vec![0u16; 200];
        let mut x = 0x1234_5678u32;
        for (i, p) in pixels.iter_mut().enumerate() {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *p = match i % 5 {
                0 => x as u16,
                1 => 0xffff,
                2 => 0xffff,
                3 => 0xf7de,
                _ => (x as u16) & 0x0841,
            };
        }
        pixels.extend(std::iter::repeat_n(0x07e0, 130));
        pixels.extend([0x07e0 ^ 0x0821, 0xf800]);
        let len = pixels.len() as u16;
        assert_eq!(decode(&encode(len, 1, &pixels)), Some((len, 1, pixels)));
    }

    #[test]
    fn turns_clockwise_in_quarter_turns() {
        // Red, green, blue / white, black, grey, three wide and two high.
        let (r, g, b, w, k, y) = (0xf800, 0x07e0, 0x001f, 0xffff, 0x0000, 0x8410);
        let frame = encode(3, 2, &[r, g, b, w, k, y]);
        assert_eq!(decode(&turn(&frame, 0).unwrap()), Some((3, 2, vec![r, g, b, w, k, y])));
        assert_eq!(decode(&turn(&frame, 1).unwrap()), Some((2, 3, vec![w, r, k, g, y, b])));
        assert_eq!(decode(&turn(&frame, 2).unwrap()), Some((3, 2, vec![y, k, w, b, g, r])));
        assert_eq!(decode(&turn(&frame, 3).unwrap()), Some((2, 3, vec![b, y, g, k, r, w])));
        // Only the low two bits count, as in the screen's own setting.
        assert_eq!(turn(&frame, 6), turn(&frame, 2));
        assert_eq!(turn(b"not q565", 1), None);
    }

    #[test]
    fn precise_rotation_keeps_the_centre_and_resolves_tenths_clockwise() {
        let mut pixels = vec![0; 241 * 241];
        pixels[120 * 241 + 120] = 0xf81f;
        pixels[20 * 241 + 120] = 0x07e0;
        let mut out = Vec::new();
        rotate_pixels(241, 241, &pixels, 376, &mut out);
        assert_eq!(out[120 * 241 + 120], 0xf81f);
        // A green dot 100 pixels above centre lands near (181.01, 40.77).
        let dot = 41 * 241 + 181;
        assert!(out[dot] > out[dot - 241] && out[dot - 241] > 0);
        assert_eq!((out[dot] | out[dot - 241]) & !0x07e0, 0);
        let previous = out.clone();
        rotate_pixels(241, 241, &pixels, 377, &mut out);
        assert!(out[dot + 1] > previous[dot + 1]);
    }

    #[test]
    fn fractional_turn_keeps_the_visible_circle_filled_and_dimensions_fixed() {
        let pixels = vec![0xffff; 320 * 320];
        let (mut scratch, mut out) = (Vec::new(), Vec::new());
        for angle in [1, 376, 899, 1361, 2250, 3599] {
            encode_rotated_into(320, 320, &pixels, angle, &mut scratch, &mut out);
            let (w, h, rotated) = decode(&out).unwrap();
            assert_eq!((w, h), (320, 320));
            for (i, &pixel) in rotated.iter().enumerate() {
                let (x, y) = (2 * (i as i32 % 320) - 319, 2 * (i as i32 / 320) - 319);
                if x * x + y * y <= 320 * 320 {
                    assert_eq!(pixel, 0xffff, "angle {angle}, pixel {i}");
                }
            }
        }
    }

    #[test]
    fn four_quarter_turns_give_back_a_cam_frame() {
        let mut frame = CAM_FRAME.to_vec();
        for _ in 0..4 {
            frame = turn(&frame, 1).expect("turned frame decodes");
        }
        assert_eq!(frame, CAM_FRAME);
    }

    #[test]
    fn decode_rejects_short_headers_and_overflowing_ops() {
        // 4..7-byte slices with valid magic must return None, not panic.
        for len in 0..8 {
            assert_eq!(decode(&b"q565\x01\x00\x01"[..len]), None, "len={len}");
        }
        // Header exceeding MAX_PIXELS is rejected before allocating.
        let mut huge = Vec::from(&b"q565"[..]);
        huge.extend_from_slice(&5000u16.to_le_bytes());
        huge.extend_from_slice(&5000u16.to_le_bytes());
        huge.push(OP_END);
        assert_eq!(decode(&huge), None);

        // OP_RUN exceeding width * height is rejected.
        let mut run_overflow = Vec::from(&b"q565"[..]);
        run_overflow.extend_from_slice(&2u16.to_le_bytes());
        run_overflow.extend_from_slice(&1u16.to_le_bytes());
        run_overflow.push(OP_RUN | 10);
        run_overflow.push(OP_END);
        assert_eq!(decode(&run_overflow), None);

        // Extra single-pixel ops past width * height are rejected.
        let mut extra_px = Vec::from(&b"q565"[..]);
        extra_px.extend_from_slice(&1u16.to_le_bytes());
        extra_px.extend_from_slice(&1u16.to_le_bytes());
        extra_px.extend_from_slice(&[0x00, 0x00, OP_END]);
        assert_eq!(decode(&extra_px), None);
    }

    #[test]
    fn encode_into_reuses_buffer_and_matches_cam_frame() {
        let (w, h, pixels) = decode(CAM_FRAME).unwrap();
        let mut out = vec![0xaa; 32];
        encode_into(2, 1, &[0xf800, 0x001f], &mut out);
        assert_eq!(decode(&out), Some((2, 1, vec![0xf800, 0x001f])));
        encode_into(w, h, &pixels, &mut out);
        assert_eq!(out, CAM_FRAME);
    }

    #[test]
    fn tiled_turn_pixels_handles_non_square_frames_larger_than_tile() {
        let (w, h) = (70u16, 45u16);
        let pixels: Vec<u16> = (0..(usize::from(w) * usize::from(h))).map(|i| (i * 37) as u16).collect();
        let mut cur = pixels.clone();
        let mut scratch = Vec::new();
        let (mut cw, mut ch) = (w, h);
        for _ in 0..4 {
            let (nw, nh) = turn_pixels(cw, ch, &cur, 1, &mut scratch);
            assert_eq!((nw, nh), (ch, cw));
            std::mem::swap(&mut cur, &mut scratch);
            (cw, ch) = (nw, nh);
        }
        assert_eq!((cw, ch), (w, h));
        assert_eq!(cur, pixels);

        // Turn 1 followed by turn 3 is the identity too.
        let (tw, th) = turn_pixels(w, h, &pixels, 1, &mut cur);
        let (rw, rh) = turn_pixels(tw, th, &cur, 3, &mut scratch);
        assert_eq!((rw, rh), (w, h));
        assert_eq!(scratch, pixels);
    }
}
