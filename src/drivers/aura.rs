//! ASUS Aura through the local OpenRGB SDK, protocol v0. No USB takeover.
//! Three onboard LEDs were visually confirmed. External headers are unverified.
//! Only the layout reported by the TUF GAMING B550M-PLUS is accepted.
//! Controller indices are transient. Check the board and zone map on the
//! same socket before a write. Never change mode, save a profile or write flash.
use super::{Bus, Driver, Found, Model, Reading, Vendor};
use anyhow::{bail, ensure, Context, Result};
use camless_core::lighting::{Lighting, Rgb};
use camless_core::status::{Device, LightChannel, Unit};
use hidapi::HidApi;
use std::{
    ffi::CString,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

const BOARD: &str = "ASUS TUF GAMING B550M-PLUS";
const NAME: &str = "ASUS Aura · B550M-PLUS";
const PORTS: [&str; 4] = ["onboard", "rgb1", "rgb2", "argb1"];
const LABELS: [&str; 6] = [
    "LED 1",
    "LED 2",
    "LED 3",
    "RGB Header 1",
    "RGB Header 2",
    "Addressable RGB Header 1",
];
static AURA: Vendor = Vendor {
    name: "ASUS",
    app: "Aura",
    processes: &[],
};
pub const MODEL: Model = Model {
    bus: Bus::Host,
    experimental: true,
    vendor: Some(&AURA),
    ..Model::hid(0, 0, "asus-aura", "ASUS Aura · B550M-PLUS", open)
};

pub fn found(count: u16) -> Found {
    Found {
        model: &MODEL,
        id: MODEL.slug.into(),
        path: CString::new(count.to_string()).unwrap(),
    }
}

struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(n <= self.0.len(), "short OpenRGB data");
        let (v, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(v)
    }
    fn short(&mut self) -> Result<usize> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?) as usize)
    }
    fn word(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn string(&mut self) -> Result<&'a str> {
        let len = self.short()?;
        Ok(std::str::from_utf8(self.take(len)?)?.trim_end_matches(char::from(0)))
    }
}

#[derive(Debug, PartialEq, Clone)]
struct Map {
    fw: String,
    size: u16,
    max: u16,
    direct: bool,
}
fn parse(raw: &[u8]) -> Result<Option<Map>> {
    let mut r = Bytes(raw);
    ensure!(r.word()? as usize == raw.len(), "incorrect OpenRGB size");
    if r.word()? != 0 || r.string()? != BOARD {
        return Ok(None);
    }
    ensure!(
        r.string()? == "ASUS Aura USB Mainboard Device",
        "unknown board layout"
    );
    let fw = r.string()?.to_owned();
    r.string()?;
    r.string()?;
    let modes = r.short()?;
    let active = r.word()?;
    let mut direct = false;
    for i in 0..modes {
        let name = r.string()?;
        if i as u32 == active {
            direct = name == "Direct"
        }
        r.take(9 * 4)?;
        let colors = r.short()?;
        r.take(colors * 4)?;
    }
    ensure!(
        r.short()? == 2 && r.string()? == "Aura Mainboard",
        "missing Aura Mainboard"
    );
    r.take(12)?;
    ensure!(r.word()? == 5 && r.short()? == 0, "unexpected Aura zone");
    ensure!(r.string()? == LABELS[5], "unknown ARGB zone");
    r.take(8)?;
    let max = r.word()?.min(500) as u16;
    let size = u16::try_from(r.word()?)?;
    ensure!(
        size <= max && r.short()? == 0 && r.short()? == 5 + size as usize,
        "invalid LED count"
    );
    for name in &LABELS[..5] {
        ensure!(
            r.string()? == format!("Aura Mainboard, {name}"),
            "unknown LED map"
        );
        r.word()?;
    }
    Ok(Some(Map {
        fw,
        size,
        max,
        direct,
    }))
}

fn send(s: &mut TcpStream, id: u32, cmd: u32, body: &[u8]) -> Result<()> {
    let mut packet = b"ORGB".to_vec();
    for n in [id, cmd, body.len() as u32] {
        packet.extend(n.to_le_bytes())
    }
    packet.extend(body);
    s.write_all(&packet)?;
    Ok(())
}
fn request(s: &mut TcpStream, id: u32, cmd: u32) -> Result<Vec<u8>> {
    send(s, id, cmd, if cmd == 1 { &[0; 4] } else { &[] })?;
    let mut header = [0; 16];
    s.read_exact(&mut header)?;
    let mut r = Bytes(&header);
    ensure!(
        r.take(4)? == b"ORGB" && r.word()? == id && r.word()? == cmd,
        "OpenRGB device list changed"
    );
    let n = r.word()? as usize;
    ensure!(n <= 2_097_152, "oversized SDK reply");
    let mut body = vec![0; n];
    s.read_exact(&mut body)?;
    Ok(body)
}
fn read_map(s: &mut TcpStream, id: u32) -> Result<Map> {
    parse(&request(s, id, 1)?)?.context("ASUS board disconnected or reordered")
}
fn connect() -> Result<(TcpStream, u32, Map)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], 6742));
    let timeout = Duration::from_millis(650);
    let mut s = TcpStream::connect_timeout(&addr, timeout)
        .context("Start the OpenRGB SDK server on 127.0.0.1:6742")?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.set_nodelay(true)?;
    let count = Bytes(&request(&mut s, 0, 0)?).word()?;
    ensure!(count <= 128, "invalid controller count");
    for id in 0..count {
        if let Some(map) = parse(&request(&mut s, id, 1)?)? {
            return Ok((s, id, map));
        }
    }
    bail!("OpenRGB does not list {BOARD}")
}

fn strip_command(pixels: &[Rgb]) -> Result<Vec<u8>> {
    ensure!(
        (1..=500).contains(&pixels.len()),
        "invalid ARGB frame length"
    );
    let mut body = (10 + 4 * pixels.len() as u32).to_le_bytes().to_vec();
    body.extend(1u32.to_le_bytes());
    body.extend((pixels.len() as u16).to_le_bytes());
    for &[r, g, b] in pixels {
        body.extend([r, g, b, 0]);
    }
    Ok(body)
}
fn single(index: usize, [r, g, b]: Rgb) -> Vec<u8> {
    let mut body = (index as u32).to_le_bytes().to_vec();
    body.extend([r, g, b, 0]);
    body
}
#[derive(Clone)]
struct Scene {
    light: Lighting,
    level: u8,
    start: Instant,
}
type Scenes = Arc<Mutex<[Option<Scene>; 4]>>;
struct Aura {
    count: u16,
    scenes: Scenes,
    wake: mpsc::SyncSender<()>,
    status: mpsc::Receiver<Result<Map>>,
    map: Option<Map>,
    changed: bool,
}
fn length(port: usize, n: u16) -> usize {
    [3, 1, 1, n as usize][port]
}
fn worker(
    n: u16,
    rx: mpsc::Receiver<()>,
    scenes: Scenes,
    tx: &mpsc::Sender<Result<Map>>,
) -> Result<()> {
    let (mut s, id, map) = connect()?;
    ensure!(map.direct, "select Direct on the ASUS board in OpenRGB");
    ensure!(n <= map.max, "ARGB size exceeds the board's limit");
    tx.send(Ok(map)).ok();
    let mut sent: [Vec<Rgb>; 4] = Default::default();
    let mut wait = Duration::from_secs(4);
    loop {
        if let Err(RecvTimeoutError::Disconnected) = rx.recv_timeout(wait) {
            return Ok(());
        }
        let tick = Instant::now();
        let mut current = read_map(&mut s, id)?;
        ensure!(current.direct, "select Direct on the ASUS board in OpenRGB");
        let active = scenes.lock().unwrap().clone();
        let mut moving = false;
        for (port, scene) in active.iter().enumerate() {
            let Some(scene) = scene else {
                sent[port].clear();
                continue;
            };
            moving |= matches!(scene.light, Lighting::Effect { .. });
            let frame = super::aura_fx::frame(
                &scene.light,
                length(port, n),
                scene.start.elapsed().as_secs_f32(),
                scene.level,
            );
            if sent[port] == frame {
                continue;
            }
            if port == 3 {
                ensure!(n > 0 && n <= current.max, "invalid ARGB strip size");
                if current.size != n {
                    let mut resize = 1u32.to_le_bytes().to_vec();
                    resize.extend(u32::from(n).to_le_bytes());
                    send(&mut s, id, 1000, &resize)?;
                    current = read_map(&mut s, id)?;
                    ensure!(
                        current.direct && current.size == n,
                        "OpenRGB did not accept the new LED count"
                    );
                }
                send(&mut s, id, 1051, &strip_command(&frame)?)?;
            } else {
                // Only address the selected LEDs. The two RGB headers are
                // in the same OpenRGB zone as the three onboard LEDs.
                let first = [0, 3, 4][port];
                for (i, &color) in frame.iter().enumerate() {
                    if sent[port].get(i) != Some(&color) {
                        send(&mut s, id, 1052, &single(first + i, color))?;
                    }
                }
            }
            sent[port] = frame;
        }
        // Bound SDK traffic and drop missed frames instead of replaying them.
        wait = if moving {
            Duration::from_millis(66)
                .saturating_sub(tick.elapsed())
                .max(Duration::from_millis(5))
        } else {
            Duration::from_secs(4)
        };
    }
}
fn start(count: u16) -> Result<Aura> {
    ensure!(count <= 500, "ARGB length must be 0 to 500");
    let (wake, rx) = mpsc::sync_channel(1);
    let (tx, status) = mpsc::channel();
    let pending: Scenes = Default::default();
    let copy = pending.clone();
    std::thread::Builder::new()
        .name("ASUS Aura SDK".into())
        .spawn(move || {
            if let Err(e) = worker(count, rx, copy, &tx) {
                let _ = tx.send(Err(e));
            }
        })?;
    Ok(Aura {
        count,
        scenes: pending,
        wake,
        status,
        map: None,
        changed: false,
    })
}
fn open(_: &HidApi, found: &Found) -> Result<Box<dyn Driver>> {
    Ok(Box::new(start(found.path.to_str()?.parse()?)?))
}
impl Driver for Aura {
    fn describe(&self) -> Device {
        let mut info = Device {
            name: NAME.into(),
            verified: MODEL.verified(),
            experimental: MODEL.is_experimental(),
            ..Default::default()
        };
        if let Some(map) = &self.map {
            info.firmware = Some(map.fw.clone());
            for (i, id) in PORTS.iter().enumerate() {
                info.lights.push(LightChannel {
                    id: id.to_string(),
                    name: [
                        "Onboard LEDs",
                        "RGB 1 · 12 V",
                        "RGB 2 · 12 V",
                        "ARGB Header 1 · 5 V",
                    ][i]
                        .into(),
                    leds: length(i, self.count) as u16,
                    modes: vec![],
                    ..Default::default()
                });
            }
        }
        info
    }
    fn sensors(&self) -> Vec<(&'static str, &'static str, Unit)> {
        vec![]
    }
    fn set_duties(&mut self, values: &[(&str, u8)]) -> Result<()> {
        ensure!(values.is_empty(), "Aura has no fan control");
        Ok(())
    }
    fn poll(&mut self) -> Result<Reading> {
        match self.status.try_recv() {
            Ok(v) => self.accept_discovery(v)?,
            Err(mpsc::TryRecvError::Disconnected) => {
                bail!("OpenRGB disconnected. Check the SDK server and Direct mode")
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        Ok(Reading::default())
    }
    fn poll_status(&mut self) -> Result<Reading> {
        if self.map.is_some() {
            return self.poll();
        }
        // OpenRGB discovery runs on a worker. Only the CLI waits for it;
        // don't hold up the daemon's fan and sensor polling.
        match self.status.recv_timeout(Duration::from_secs(3)) {
            Ok(v) => self.accept_discovery(v)?,
            Err(RecvTimeoutError::Timeout) => bail!("OpenRGB Aura discovery timed out"),
            Err(RecvTimeoutError::Disconnected) => {
                bail!("OpenRGB disconnected. Check the SDK server and Direct mode")
            }
        }
        Ok(Reading::default())
    }
    fn changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
    fn leave_light(&mut self, id: &str) {
        if let Some(i) = PORTS.iter().position(|x| *x == id) {
            self.scenes.lock().unwrap()[i] = None;
            let _ = self.wake.try_send(());
        }
    }
    fn apply_light(&mut self, id: &str, config: &camless_core::lighting::Light) -> Result<()> {
        let mut full = config.clone();
        full.brightness = 100;
        self.set_scene(id, full.to_lighting()?, config.brightness)
    }
    fn set_lighting(&mut self, light: &str, lighting: &Lighting) -> Result<()> {
        self.set_scene(light, lighting.clone(), 100)
    }
}
impl Aura {
    fn accept_discovery(&mut self, result: Result<Map>) -> Result<()> {
        self.map = Some(result?);
        self.changed = true;
        Ok(())
    }

    fn set_scene(&mut self, light: &str, lighting: Lighting, level: u8) -> Result<()> {
        let i = PORTS
            .iter()
            .position(|id| *id == light)
            .context("unknown Aura zone")?;
        ensure!(
            self.map.is_some() && (i < 3 || self.count > 0),
            "Aura zone not ready"
        );
        self.scenes.lock().unwrap()[i] = Some(Scene {
            light: lighting,
            level,
            start: Instant::now(),
        });
        match self.wake.try_send(()) {
            Err(mpsc::TrySendError::Disconnected(_)) => bail!("OpenRGB disconnected"),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pending_aura() -> (Aura, mpsc::Sender<Result<Map>>, mpsc::Receiver<()>) {
        let (wake, rx) = mpsc::sync_channel(1);
        let (tx, status) = mpsc::channel();
        (Aura {
            count: 8,
            scenes: Default::default(),
            wake,
            status,
            map: None,
            changed: false,
        }, tx, rx)
    }

    #[test]
    fn one_shot_status_waits_for_aura_discovery() {
        let (mut dev, tx, rx) = pending_aura();
        // The service's ordinary poll must stay non-blocking during discovery.
        assert!(dev.poll().is_ok());
        assert!(dev.describe().lights.is_empty());
        let discovery = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            tx.send(Ok(Map {
                fw: "AULA3-AR42-0222".into(),
                size: 8,
                max: 500,
                direct: true,
            }))
            .unwrap();
        });
        let (info, reading) = crate::status_snapshot(&mut dev);
        discovery.join().unwrap();
        reading.unwrap();
        assert_eq!(info.firmware.as_deref(), Some("AULA3-AR42-0222"));
        assert_eq!(
            info.lights.iter().map(|l| (l.id.as_str(), l.leds)).collect::<Vec<_>>(),
            vec![("onboard", 3), ("rgb1", 1), ("rgb2", 1), ("argb1", 8)]
        );
        assert!(rx.try_recv().is_err(), "status must not request lighting writes");
    }

    #[test]
    fn one_shot_status_reports_delayed_discovery_failure() {
        let (mut dev, tx, _) = pending_aura();
        let discovery = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            tx.send(Err(anyhow::anyhow!("select Direct on the ASUS board in OpenRGB"))).unwrap();
        });
        let (info, reading) = crate::status_snapshot(&mut dev);
        discovery.join().unwrap();
        assert!(reading.unwrap_err().to_string().contains("select Direct"));
        assert!(info.firmware.is_none());
        assert!(info.lights.is_empty());
    }

    #[test]
    fn one_shot_status_times_out_without_discovery() {
        let (mut dev, _tx, _) = pending_aura();
        let (info, reading) = crate::status_snapshot(&mut dev);
        assert!(reading.unwrap_err().to_string().contains("timed out"));
        assert!(info.firmware.is_none());
        assert!(info.lights.is_empty());
    }

    #[test]
    fn zero_length_header_is_visible_but_cannot_write() {
        let (wake, rx) = mpsc::sync_channel(1);
        let (_, status) = mpsc::channel();
        let mut dev = Aura {
            count: 0,
            scenes: Default::default(),
            wake,
            status,
            map: Some(Map {
                fw: String::new(),
                size: 0,
                max: 500,
                direct: true,
            }),
            changed: false,
        };
        let lights = dev.describe().lights;
        assert_eq!(lights.len(), 4);
        assert_eq!(lights[0].id, "onboard");
        assert_eq!(lights[0].leds, 3);
        assert_eq!(lights[3].id, "argb1");
        assert_eq!(lights[3].leds, 0);
        assert!(dev
            .set_lighting("argb1", &Lighting::Fixed([1, 2, 3]))
            .is_err());
        assert!(dev.set_lighting("argb1", &Lighting::Off).is_err());
        assert!(rx.try_recv().is_err());
        dev.count = 500;
        assert_eq!(dev.describe().lights[3].leds, 500);
        dev.set_lighting("argb1", &Lighting::Fixed([1, 2, 3]))
            .unwrap();
        assert_eq!(
            dev.scenes.lock().unwrap()[3].as_ref().unwrap().light,
            Lighting::Fixed([1, 2, 3])
        );
        dev.leave_light("argb1");
        assert!(dev.scenes.lock().unwrap()[3].is_none());
    }

    #[test]
    fn led_packets_preserve_other_outputs() {
        for i in 0..5 {
            let b = single(i, [12, 34, 56]);
            assert_eq!(b, [i as u8, 0, 0, 0, 12, 34, 56, 0]);
        }
        for n in [1u16, 60, 240, 500] {
            let b = strip_command(&vec![[1, 2, 3]; n as usize]).unwrap();
            assert_eq!(b.len(), 10 + 4 * n as usize);
            assert_eq!(&b[4..8], &1u32.to_le_bytes());
            assert_eq!(&b[8..10], &n.to_le_bytes());
            assert_eq!(&b[10..], &[1, 2, 3, 0].repeat(n as usize));
        }
        for n in [0, 501] {
            assert!(strip_command(&vec![[0; 3]; n]).is_err());
        }
    }
    // Synthetic v0 descriptor matching the observed board layout, without
    // serial numbers, host paths or other controllers from the SDK server.
    fn descriptor(n: u16) -> Vec<u8> {
        fn string(b: &mut Vec<u8>, s: &str) {
            b.extend((s.len() as u16 + 1).to_le_bytes());
            b.extend(s.as_bytes());
            b.push(0);
        }
        let mut b = vec![0; 8];
        for s in [
            BOARD,
            "ASUS Aura USB Mainboard Device",
            "AULA3-AR42-0222",
            "",
            "",
        ] {
            string(&mut b, s);
        }
        b.extend(1u16.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        string(&mut b, "Direct");
        b.extend([0; 38]);
        b.extend(2u16.to_le_bytes());
        for (name, kind, max, size) in [
            ("Aura Mainboard", 0u32, 5u32, 5u32),
            (LABELS[5], 1, 500, n.into()),
        ] {
            string(&mut b, name);
            for v in [kind, 0, max, size] {
                b.extend(v.to_le_bytes());
            }
            b.extend([0; 2]);
        }
        b.extend((5 + n).to_le_bytes());
        for label in &LABELS[..5] {
            string(&mut b, &format!("Aura Mainboard, {label}"));
            b.extend([0; 4]);
        }
        let len = b.len() as u32;
        b[..4].copy_from_slice(&len.to_le_bytes());
        b
    }

    #[test]
    fn checks_the_layout_before_using_led_indices() {
        for n in [0, 8, 500] {
            let map = parse(&descriptor(n)).unwrap().unwrap();
            assert!(map.direct);
            assert_eq!((map.size, map.max), (n, 500));
        }
        assert!(parse(&descriptor(501)).is_err());
        let mut b = descriptor(0);
        let pos = b.windows(6).position(|s| s == b"Direct").unwrap();
        b[pos] = b'X';
        assert!(!parse(&b).unwrap().unwrap().direct);
        let pos = b.windows(5).position(|s| s == b"LED 1").unwrap();
        b[pos + 4] = b'2';
        assert!(parse(&b).is_err());
        let mut b = descriptor(0);
        for len in 8..b.len() {
            b[..4].copy_from_slice(&(len as u32).to_le_bytes());
            assert!(parse(&b[..len]).is_err());
        }
    }

    #[test]
    fn ignores_other_controllers() {
        assert!(parse(&[8, 0, 0, 0, 4, 0, 0, 0]).unwrap().is_none());
        assert!(parse(&[8, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }
    #[test]
    #[ignore = "needs the ASUS board and a local OpenRGB server, read only"]
    fn real_board_probe() {
        let (_, _, map) = connect().unwrap();
        println!("{map:?}");
        assert!(map.direct);
    }
}
