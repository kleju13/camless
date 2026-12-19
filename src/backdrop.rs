//! A moving background a page hands over, which camless plays under the page.
//!
//! Most of what a browser costs on the LCD is redrawing and capturing the whole page
//! for every frame of a moving background. A page that knows camless can bake its
//! background into a loop of frames once, hand it over through
//! `window.nzxt.v1.camless.background`, and from then on draw only what lies over it,
//! on a transparent page. camless plays the loop and lays the page's latest frame over
//! it, so the browser repaints only when the page itself changes.

use crate::{cdp, q565, web};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// The DevTools binding the page's messages arrive through.
pub const BINDING: &str = "__camless";
/// 20 s at 30 fps; as Q565, a loop of 640×640 frames this long takes a few tens of MB.
const MAX_FRAMES: usize = 600;
const MAX_BYTES: usize = 64 << 20;
const MAX_RATE: f64 = 8.0;

/// `window.nzxt.v1.camless`, run after CAM's `window.nzxt.v1`. Each call resolves once
/// camless has taken the message in, so a page sending frames waits for camless. Frames
/// inside the page do not get it.
pub const BRIDGE: &str = r#"(() => {
  const send = window.__camless;
  if (typeof send !== "function" || window.top !== window) return;
  let seq = 0;
  const waiting = new Map();
  const call = (op, args) => new Promise((resolve, reject) => {
    const id = ++seq;
    waiting.set(id, { resolve, reject });
    send(JSON.stringify(Object.assign({}, args, { id, op })));
  });
  window.nzxt.v1.camless = {
    version: 1,
    background: {
      begin: (fps, frames) => call("begin", { fps, frames }),
      frame: (index, png) => call("frame", { index, png }),
      end: () => call("end"),
      clear: () => call("clear"),
      speed: (rate) => call("speed", { rate }),
    },
    _reply(id, error) {
      const w = waiting.get(id);
      if (!w) return;
      waiting.delete(id);
      if (error) w.reject(new Error(error));
      else w.resolve();
    },
  };
})();"#;

/// The answer to message `id`, as an expression for the page.
pub fn reply(id: u64, error: Option<&str>) -> String {
    format!("window.nzxt && window.nzxt.v1.camless && window.nzxt.v1.camless._reply({id}, {})", json!(error))
}

/// What a message changed for the browser, which draws the page on black while there
/// is no loop and on nothing while there is one.
#[derive(Debug, PartialEq)]
pub enum Change {
    None,
    Started,
    Stopped,
}

struct Loading {
    fps: f64,
    frames: Vec<Option<Vec<u8>>>,
    bytes: usize,
}

struct Loop {
    fps: f64,
    /// Q565 at the screen's size, deflated: about 40 % smaller, and 0.6 ms to inflate.
    frames: Vec<Vec<u8>>,
    bytes: usize,
}

/// Pre-compiled page overlay: transparent pixels are skipped, opaque runs copy
/// pre-converted RGB565 directly, and only semi-transparent pixels blend.
enum Overlay {
    Empty,
    Sparse(SparseOverlay),
}

struct SparseOverlay {
    /// `(dst_start, src_start, len)` spans copied from `opaque_px` into `under`.
    opaque_runs: Vec<(usize, usize, usize)>,
    opaque_px: Vec<u16>,
    /// Semi-transparent pixels: `(pixel_index, premul_r, premul_g, premul_b, 255 - a)`.
    blend: Vec<(u32, u8, u8, u8, u8)>,
}

impl Overlay {
    fn from_premultiplied(rgba: &[u8]) -> Overlay {
        let mut opaque_runs = Vec::new();
        let mut opaque_px = Vec::new();
        let mut blend = Vec::new();
        let mut run_dst: Option<usize> = None;
        let mut run_src = 0usize;

        for (i, o) in rgba.chunks_exact(4).enumerate() {
            let a = o[3];
            if a == 255 {
                if run_dst.is_none() {
                    run_dst = Some(i);
                    run_src = opaque_px.len();
                }
                opaque_px.push(q565::rgb565(o[0], o[1], o[2]));
            } else {
                if let Some(dst) = run_dst.take() {
                    opaque_runs.push((dst, run_src, opaque_px.len() - run_src));
                }
                if a > 0 {
                    blend.push((i as u32, o[0], o[1], o[2], 255 - a));
                }
            }
        }
        if let Some(dst) = run_dst {
            opaque_runs.push((dst, run_src, opaque_px.len() - run_src));
        }

        if opaque_runs.is_empty() && blend.is_empty() {
            Overlay::Empty
        } else {
            Overlay::Sparse(SparseOverlay { opaque_runs, opaque_px, blend })
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Overlay::Empty)
    }

    fn apply(&self, under: &mut [u16]) {
        let Overlay::Sparse(sparse) = self else { return };
        for &(dst, src, len) in &sparse.opaque_runs {
            if let Some(slice) = under.get_mut(dst..dst + len) {
                slice.copy_from_slice(&sparse.opaque_px[src..src + len]);
            }
        }
        for &(idx, or, og, ob, inv_a) in &sparse.blend {
            let Some(u) = under.get_mut(idx as usize) else { continue };
            *u = blend_pixel(*u, or, og, ob, inv_a);
        }
    }
}

/// Exact `(x + 127) / 255` for `x` in `0..=65025` without division.
#[inline(always)]
fn div255(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

#[inline(always)]
fn blend_pixel(under: u16, or: u8, og: u8, ob: u8, inv_a: u8) -> u16 {
    let inv = u32::from(inv_a);
    let (r, g, b) = (u32::from(under >> 11), u32::from((under >> 5) & 63), u32::from(under & 31));
    let (lr, lg, lb) = (r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2);
    let r = (u32::from(or) + div255(lr * inv)).min(255);
    let g = (u32::from(og) + div255(lg * inv)).min(255);
    let b = (u32::from(ob) + div255(lb * inv)).min(255);
    ((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)) as u16
}

fn inflate_into(
    inflater: &mut Option<Box<miniz_oxide::inflate::core::DecompressorOxide>>,
    mut input: &[u8],
    out: &mut Vec<u8>,
) -> bool {
    use miniz_oxide::inflate::core::{decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF, DecompressorOxide};
    use miniz_oxide::inflate::TINFLStatus;

    let decomp = inflater.get_or_insert_with(|| Box::new(DecompressorOxide::new()));
    decomp.init();
    let initial = out.capacity().max(input.len().saturating_mul(2)).max(64);
    out.resize(initial, 0);
    let mut out_pos = 0;
    loop {
        let (status, in_consumed, out_consumed) =
            decompress(decomp, input, out, out_pos, TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
        out_pos += out_consumed;
        match status {
            TINFLStatus::Done => {
                out.truncate(out_pos);
                return true;
            }
            TINFLStatus::HasMoreOutput => {
                if in_consumed > input.len() {
                    return false;
                }
                input = &input[in_consumed..];
                let new_len = out.len().saturating_mul(2).max(64);
                out.resize(new_len, 0);
            }
            _ => return false,
        }
    }
}

pub struct Backdrop {
    loading: Option<Loading>,
    playing: Option<Loop>,
    rate: f64,
    /// The page's latest frame compiled into opaque runs and semi-transparent pixels.
    over: Overlay,
    over_changed: bool,
    /// Where in the loop, in frames, and which (frame, angle) went out last.
    pos: f64,
    shown: Option<(usize, u16)>,
    inflater: Option<Box<miniz_oxide::inflate::core::DecompressorOxide>>,
    scratch_q565: Vec<u8>,
    scratch_px: Vec<u16>,
    scratch_rot: Vec<u16>,
}

impl Default for Backdrop {
    fn default() -> Self {
        Backdrop {
            loading: None,
            playing: None,
            rate: 1.0,
            over: Overlay::Empty,
            over_changed: false,
            pos: 0.0,
            shown: None,
            inflater: None,
            scratch_q565: Vec::new(),
            scratch_px: Vec::new(),
            scratch_rot: Vec::new(),
        }
    }
}

impl Backdrop {
    pub fn active(&self) -> bool {
        self.playing.is_some()
    }

    /// Frames in the loop being played; 0 without one.
    pub fn frames(&self) -> usize {
        self.playing.as_ref().map_or(0, |l| l.frames.len())
    }

    /// One message from the page: `{ "op": "begin" | "frame" | "end" | "clear" | "speed", ... }`.
    pub fn message(&mut self, msg: &Value, w: u16, h: u16) -> Result<Change> {
        match msg["op"].as_str().unwrap_or_default() {
            "begin" => {
                let fps = msg["fps"].as_f64().filter(|f| (1.0..=60.0).contains(f)).context("fps must be 1 to 60")?;
                let n = msg["frames"]
                    .as_u64()
                    .filter(|n| (1..=MAX_FRAMES as u64).contains(n))
                    .with_context(|| format!("frames must be 1 to {MAX_FRAMES}"))?;
                self.loading = Some(Loading { fps, frames: vec![None; n as usize], bytes: 0 });
                Ok(Change::None)
            }
            "frame" => {
                let playing_bytes = self.playing.as_ref().map_or(0, |l| l.bytes);
                let loading = self.loading.as_mut().context("a frame before begin")?;
                let i = msg["index"].as_u64().map(|i| i as usize).filter(|&i| i < loading.frames.len()).context("no frame with that index")?;
                let data = msg["png"].as_str().unwrap_or_default();
                let png = cdp::base64_decode(data.strip_prefix("data:image/png;base64,").context("the frame is not a PNG data URL")?)?;
                web::rgb565_from_png_into(&png, w, h, &mut self.scratch_px)?;
                q565::encode_into(w, h, &self.scratch_px, &mut self.scratch_q565);
                let mut frame = miniz_oxide::deflate::compress_to_vec(&self.scratch_q565, 3);
                frame.shrink_to_fit();
                loading.bytes += frame.len();
                loading.bytes -= loading.frames[i].replace(frame).map_or(0, |old| old.len());
                if loading.bytes + playing_bytes > MAX_BYTES {
                    self.loading = None;
                    bail!("the background takes over {} MB", MAX_BYTES >> 20);
                }
                Ok(Change::None)
            }
            "end" => {
                let loading = self.loading.take().context("end before begin")?;
                let frames = loading.frames.into_iter().collect::<Option<Vec<_>>>().context("frames are missing")?;
                let started = self.playing.is_none();
                self.playing = Some(Loop { fps: loading.fps, frames, bytes: loading.bytes });
                (self.pos, self.shown) = (0.0, None);
                Ok(if started { Change::Started } else { Change::None })
            }
            "clear" => Ok(if self.clear() { Change::Stopped } else { Change::None }),
            "speed" => {
                self.rate = msg["rate"].as_f64().filter(|r| (0.0..=MAX_RATE).contains(r)).with_context(|| format!("rate must be 0 to {MAX_RATE}"))?;
                Ok(Change::None)
            }
            op => bail!("unknown op {op:?}"),
        }
    }

    /// Back to the page drawing everything; true if a loop was playing.
    pub fn clear(&mut self) -> bool {
        self.loading = None;
        self.over = Overlay::Empty;
        self.over_changed = false;
        (self.shown, self.rate) = (None, 1.0);
        self.inflater = None;
        self.scratch_q565 = Vec::new();
        self.scratch_px = Vec::new();
        self.scratch_rot = Vec::new();
        self.playing.take().is_some()
    }

    /// The page's latest frame, a PNG from the screencast.
    pub fn page_frame(&mut self, png: &[u8], w: u16, h: u16) -> Result<()> {
        self.over = Overlay::from_premultiplied(&premultiplied_from_png(png, w, h)?);
        self.over_changed = true;
        Ok(())
    }

    /// The frame for the screen `elapsed` after the last one, or None if it would be
    /// the same as the last.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn next(&mut self, elapsed: Duration) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        self.next_rotated_into(elapsed, 0, &mut out).then_some(out)
    }

    /// Writes the frame for the screen `elapsed` after the last one, rotated clockwise
    /// in tenths of a degree, into `out`. Returns false if the frame did not change.
    pub fn next_rotated_into(&mut self, elapsed: Duration, angle_tenths: u16, out: &mut Vec<u8>) -> bool {
        let Some(l) = self.playing.as_ref() else { return false };
        let n = l.frames.len();
        self.pos = (self.pos + elapsed.as_secs_f64() * l.fps * self.rate) % n as f64;
        let i = (self.pos as usize).min(n - 1);
        if self.shown == Some((i, angle_tenths)) && !self.over_changed {
            return false;
        }
        let compressed = &l.frames[i];
        // With no visible overlay and no rotation, the stored Q565 goes straight out
        // without decoding, compositing or re-encoding.
        if self.over.is_empty() && angle_tenths == 0 {
            if !inflate_into(&mut self.inflater, compressed, out) {
                return false;
            }
            (self.shown, self.over_changed) = (Some((i, angle_tenths)), false);
            return true;
        }
        if !inflate_into(&mut self.inflater, compressed, &mut self.scratch_q565) {
            return false;
        }
        let Some((w, h)) = q565::decode_into(&self.scratch_q565, &mut self.scratch_px) else {
            return false;
        };
        self.over.apply(&mut self.scratch_px);
        q565::encode_rotated_into(w, h, &self.scratch_px, angle_tenths, &mut self.scratch_rot, out);
        (self.shown, self.over_changed) = (Some((i, angle_tenths)), false);
        true
    }
}

/// A PNG as premultiplied RGBA of `w`×`h`; anything outside it is transparent.
/// Chromium's screencast PNGs carry premultiplied colour already, though rounding puts
/// some colours a little above their alpha: by up to 9 on a KrakenDial frame. One with
/// straight alpha has a colour far above its alpha somewhere, and is premultiplied here.
pub fn premultiplied_from_png(png_bytes: &[u8], w: u16, h: u16) -> Result<Vec<u8>> {
    const ROUNDING: u8 = 32;
    let (mut buf, fw, fh, channels) = web::decode_png(png_bytes)?;
    let (w, h) = (w as usize, h as usize);
    let mut rgba = if channels == 4 && fw == w && fh == h && buf.len() >= w * h * 4 {
        buf.truncate(w * h * 4);
        buf
    } else {
        let mut rgba = vec![0u8; w * h * 4];
        let rows = fh.min(h);
        let shown = fw.min(w);
        match channels {
            4 => {
                for y in 0..rows {
                    let src = &buf[y * fw * 4..][..shown * 4];
                    rgba[y * w * 4..][..shown * 4].copy_from_slice(src);
                }
            }
            3 => {
                for y in 0..rows {
                    for (dst, px) in rgba[y * w * 4..][..shown * 4].chunks_exact_mut(4).zip(buf[y * fw * 3..][..shown * 3].chunks_exact(3)) {
                        dst.copy_from_slice(&[px[0], px[1], px[2], 255]);
                    }
                }
            }
            2 => {
                for y in 0..rows {
                    for (dst, px) in rgba[y * w * 4..][..shown * 4].chunks_exact_mut(4).zip(buf[y * fw * 2..][..shown * 2].chunks_exact(2)) {
                        dst.copy_from_slice(&[px[0], px[0], px[0], px[1]]);
                    }
                }
            }
            _ => {
                for y in 0..rows {
                    for (dst, &v) in rgba[y * w * 4..][..shown * 4].chunks_exact_mut(4).zip(&buf[y * fw..][..shown]) {
                        dst.copy_from_slice(&[v, v, v, 255]);
                    }
                }
            }
        }
        rgba
    };
    if rgba.chunks_exact(4).any(|p| p[0].max(p[1]).max(p[2]) > p[3].saturating_add(ROUNDING)) {
        for p in rgba.chunks_exact_mut(4) {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = div255(u32::from(*c) * a) as u8;
            }
        }
    }
    Ok(rgba)
}

/// Premultiplied RGBA over RGB565.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compose(under: &mut [u16], over: &[u8]) {
    for (u, o) in under.iter_mut().zip(over.chunks_exact(4)) {
        let a = o[3];
        if a == 0 {
            continue;
        }
        if a == 255 {
            *u = q565::rgb565(o[0], o[1], o[2]);
            continue;
        }
        *u = blend_pixel(*u, o[0], o[1], o[2], 255 - a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.write_header().unwrap().write_image_data(data).unwrap();
        out
    }

    fn data_url(bytes: &[u8]) -> String {
        format!("data:image/png;base64,{}", cdp::base64_encode(bytes))
    }

    /// A 2×1 loop: frame 0 red, frame 1 blue.
    fn two_frames(b: &mut Backdrop) {
        let red = png(2, 1, png::ColorType::Rgb, &[255, 0, 0, 255, 0, 0]);
        let blue = png(2, 1, png::ColorType::Rgb, &[0, 0, 255, 0, 0, 255]);
        assert_eq!(b.message(&json!({ "op": "begin", "fps": 10, "frames": 2 }), 2, 1).unwrap(), Change::None);
        b.message(&json!({ "op": "frame", "index": 1, "png": data_url(&blue) }), 2, 1).unwrap();
        b.message(&json!({ "op": "frame", "index": 0, "png": data_url(&red) }), 2, 1).unwrap();
        assert_eq!(b.message(&json!({ "op": "end" }), 2, 1).unwrap(), Change::Started);
    }

    #[test]
    fn the_bridge_uses_the_binding() {
        assert!(BRIDGE.contains(&format!("window.{BINDING}")));
        assert_eq!(reply(3, None), "window.nzxt && window.nzxt.v1.camless && window.nzxt.v1.camless._reply(3, null)");
        assert!(reply(4, Some("a \"bad\" frame")).ends_with(r#"_reply(4, "a \"bad\" frame")"#));
    }

    #[test]
    fn plays_the_loop_at_its_rate() {
        let mut b = Backdrop::default();
        two_frames(&mut b);
        assert!(b.active() && b.frames() == 2);
        let frame = |q: Option<Vec<u8>>| q565::decode(&q.unwrap()).unwrap().2;
        assert_eq!(frame(b.next(Duration::ZERO)), vec![0xf800; 2]);
        // the same frame again is not sent again
        assert_eq!(b.next(Duration::from_millis(50)), None);
        assert_eq!(frame(b.next(Duration::from_millis(60))), vec![0x001f; 2]);
        assert_eq!(frame(b.next(Duration::from_millis(100))), vec![0xf800; 2]);
        // twice as fast skips a frame each time: 10 fps × 2 × 0.1 s = 2 frames
        b.message(&json!({ "op": "speed", "rate": 2 }), 2, 1).unwrap();
        assert_eq!(b.next(Duration::from_millis(100)), None);
        b.message(&json!({ "op": "speed", "rate": 1 }), 2, 1).unwrap();
        assert_eq!(frame(b.next(Duration::from_millis(100))), vec![0x001f; 2]);
    }

    #[test]
    fn lays_the_page_over_the_loop() {
        let mut b = Backdrop::default();
        two_frames(&mut b);
        // left pixel opaque white, right one transparent
        b.page_frame(&png(2, 1, png::ColorType::Rgba, &[255, 255, 255, 255, 0, 0, 0, 0]), 2, 1).unwrap();
        let (_, _, px) = q565::decode(&b.next(Duration::ZERO).unwrap()).unwrap();
        assert_eq!(px, vec![0xffff, 0xf800]);
    }

    #[test]
    fn refuses_what_is_not_a_whole_loop() {
        let mut b = Backdrop::default();
        let msg = |b: &mut Backdrop, v: Value| b.message(&v, 2, 1).map_err(|e| e.to_string());
        assert!(msg(&mut b, json!({ "op": "frame", "index": 0, "png": "" })).unwrap_err().contains("before begin"));
        assert!(msg(&mut b, json!({ "op": "begin", "fps": 10, "frames": 0 })).is_err());
        assert!(msg(&mut b, json!({ "op": "begin", "fps": 0, "frames": 2 })).is_err());
        assert!(msg(&mut b, json!({ "op": "begin", "fps": 10, "frames": MAX_FRAMES + 1 })).is_err());
        msg(&mut b, json!({ "op": "begin", "fps": 10, "frames": 2 })).unwrap();
        assert!(msg(&mut b, json!({ "op": "frame", "index": 2, "png": "" })).unwrap_err().contains("index"));
        assert!(msg(&mut b, json!({ "op": "frame", "index": 0, "png": "data:image/jpeg;base64,AAAA" })).unwrap_err().contains("PNG"));
        assert!(msg(&mut b, json!({ "op": "end" })).unwrap_err().contains("missing"));
        assert!(!b.active());
        assert!(msg(&mut b, json!({ "op": "speed", "rate": 9 })).is_err());
        assert!(msg(&mut b, json!({ "op": "spin" })).unwrap_err().contains("unknown"));
    }

    #[test]
    fn clearing_gives_the_page_the_screen_back() {
        let mut b = Backdrop::default();
        assert_eq!(b.message(&json!({ "op": "clear" }), 2, 1).unwrap(), Change::None);
        two_frames(&mut b);
        // a new loop over a playing one changes nothing for the browser
        two_frames_again(&mut b);
        assert_eq!(b.message(&json!({ "op": "clear" }), 2, 1).unwrap(), Change::Stopped);
        assert!(!b.active() && b.next(Duration::ZERO).is_none());
    }

    fn two_frames_again(b: &mut Backdrop) {
        let red = png(2, 1, png::ColorType::Rgb, &[255, 0, 0, 255, 0, 0]);
        b.message(&json!({ "op": "begin", "fps": 10, "frames": 1 }), 2, 1).unwrap();
        b.message(&json!({ "op": "frame", "index": 0, "png": data_url(&red) }), 2, 1).unwrap();
        assert_eq!(b.message(&json!({ "op": "end" }), 2, 1).unwrap(), Change::None);
        assert_eq!(b.frames(), 1);
    }

    #[test]
    fn straight_alpha_is_premultiplied() {
        // half-transparent red: straight, then as Chromium's screencast has it
        let straight = premultiplied_from_png(&png(1, 1, png::ColorType::Rgba, &[255, 0, 0, 128]), 2, 1).unwrap();
        let premultiplied = premultiplied_from_png(&png(1, 1, png::ColorType::Rgba, &[128, 0, 0, 128]), 2, 1).unwrap();
        assert_eq!(straight, vec![128, 0, 0, 128, 0, 0, 0, 0]);
        assert_eq!(straight, premultiplied);
        // a premultiplied pixel rounded a little above its alpha is not premultiplied again
        let rounded = premultiplied_from_png(&png(1, 1, png::ColorType::Rgba, &[70, 73, 85, 84]), 1, 1).unwrap();
        assert_eq!(rounded, vec![70, 73, 85, 84]);
        // half red over blue
        let mut under = vec![0x001f];
        compose(&mut under, &straight[..4]);
        let (r, g, b) = (under[0] >> 11, under[0] >> 5 & 63, under[0] & 31);
        assert_eq!((r, g, b), (16, 0, 15));
    }

    #[test]
    fn sparse_overlay_matches_reference_pixel_by_pixel() {
        // Test every alpha 0..=255 (transparent, semi-transparent, and opaque runs)
        // over varied RGB565 under-pixels against the exact / 255 reference formula.
        let n = 512usize;
        let mut under_ref: Vec<u16> = (0..n).map(|i| ((i * 197 + 13) & 0xffff) as u16).collect();
        let mut under_sparse = under_ref.clone();
        let mut over = Vec::with_capacity(n * 4);
        for i in 0..n {
            let a = match i % 16 {
                0..=3 => 0,
                4..=7 => 255,
                _ => ((i * 29) & 0xff) as u8,
            };
            let premul = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
            over.extend_from_slice(&[premul((i * 7) as u8), premul((i * 13) as u8), premul((i * 23) as u8), a]);
        }

        for (u, o) in under_ref.iter_mut().zip(over.chunks_exact(4)) {
            let a = u32::from(o[3]);
            if a == 0 {
                continue;
            }
            let (r, g, b) = (u32::from(*u >> 11), u32::from(*u >> 5 & 63), u32::from(*u & 31));
            let low = [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2];
            let [r, g, b] = [0, 1, 2].map(|c| (u32::from(o[c]) + (low[c] * (255 - a) + 127) / 255).min(255));
            *u = ((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)) as u16;
        }

        let overlay = Overlay::from_premultiplied(&over);
        assert!(!overlay.is_empty());
        overlay.apply(&mut under_sparse);
        assert_eq!(under_sparse, under_ref);

        let mut under_dense = (0..n).map(|i| ((i * 197 + 13) & 0xffff) as u16).collect::<Vec<_>>();
        compose(&mut under_dense, &over);
        assert_eq!(under_dense, under_ref);
    }

    #[test]
    fn precise_rotation_composes_overlay_first_and_refreshes_a_still_loop() {
        let mut b = Backdrop::default();
        two_frames(&mut b);
        b.page_frame(&png(2, 1, png::ColorType::Rgba, &[0, 0, 255, 255, 0, 0, 0, 0]), 2, 1).unwrap();
        let mut out = Vec::new();
        assert!(b.next_rotated_into(Duration::ZERO, 376, &mut out));
        let (w, h, px) = q565::decode(&out).unwrap();
        assert_eq!((w, h), (2, 1));
        // Both pixels blend the blue overlay with the red background.
        assert!(px.iter().all(|p| p & 31 != 0 && p >> 11 != 0 && p & 0x07e0 == 0));
        assert!(!b.next_rotated_into(Duration::ZERO, 376, &mut out));
        assert!(b.next_rotated_into(Duration::ZERO, 377, &mut out));
        assert!(b.next_rotated_into(Duration::ZERO, 0, &mut out));
        assert_eq!(q565::decode(&out).unwrap().2, vec![0x001f, 0xf800]);
    }

    #[test]
    fn empty_overlay_bypasses_decode_and_still_rotates_when_turned() {
        let mut b = Backdrop::default();
        two_frames(&mut b);
        // Fully transparent overlay compiles to Overlay::Empty.
        b.page_frame(&png(2, 1, png::ColorType::Rgba, &[0; 8]), 2, 1).unwrap();
        assert!(b.over.is_empty());

        let mut out = Vec::new();
        b.scratch_px.clear();
        assert!(b.next_rotated_into(Duration::ZERO, 0, &mut out));
        let expected_q565 = q565::encode(2, 1, &[0xf800, 0xf800]);
        assert_eq!(out, expected_q565);
        // Bypass did not decode into scratch_px.
        assert!(b.scratch_px.is_empty());

        // Rotating with an empty overlay still decodes and produces the rotated dimensions.
        assert!(b.next_rotated_into(Duration::ZERO, 900, &mut out));
        assert_eq!(b.scratch_px.len(), 2);
        assert_eq!(q565::decode(&out), Some((1, 2, vec![0xf800, 0xf800])));
    }

    #[test]
    fn memory_cap_applies_across_playing_and_loading_combined() {
        let mut b = Backdrop::default();
        b.playing = Some(Loop { fps: 10.0, frames: vec![vec![0; 4]], bytes: MAX_BYTES - 4 });
        b.message(&json!({ "op": "begin", "fps": 10, "frames": 1 }), 2, 1).unwrap();
        let red = png(2, 1, png::ColorType::Rgb, &[255, 0, 0, 255, 0, 0]);
        let err = b.message(&json!({ "op": "frame", "index": 0, "png": data_url(&red) }), 2, 1).unwrap_err();
        assert!(err.to_string().contains("over 64 MB"), "{err}");
        assert!(b.loading.is_none());
        assert!(b.active());
    }
}
