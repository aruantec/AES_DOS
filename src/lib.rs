//! AruanBox. Original real-mode PC interpreter and DOS services.
//! All guest paths address a private in-memory volume. No guest program
//! or batch file is ever executed by the host.
mod cpu;
mod fcb;
mod dos;
mod video;
mod font;
mod sound;
mod hardware;
mod wide;
mod fpu;
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    io::Read,
    path::Path,
};
type Res<T> = Result<T, String>;
const AX: usize = 0;
const CX: usize = 1;
const DX: usize = 2;
const BX: usize = 3;
const SP: usize = 4;
const BP: usize = 5;
const SI: usize = 6;
const DI: usize = 7;
const ES: usize = 0;
const CS: usize = 1;
const SS: usize = 2;
const DS: usize = 3;
const CF: u16 = 1;
const PF: u16 = 4;
const AF: u16 = 16;
const ZF: u16 = 64;
const SF: u16 = 128;
const IF: u16 = 512;
const DF: u16 = 1024;
const OF: u16 = 2048;
const PSP: u16 = 0x1000;
const LIMIT: usize = 64 << 20;
fn addr(s: u16, o: u16) -> usize {
    ((s as usize) * 16 + o as usize) & 0xfffff
}
fn norm(s: &str) -> String {
    s.replace('\\', "/")
        .trim_start_matches("C:")
        .trim_start_matches('/')
        .trim_start_matches("./")
        .to_ascii_uppercase()
}
fn executable(p: &str) -> bool {
    p.ends_with(".COM") || p.ends_with(".EXE")
}
type Drive = BTreeMap<String, Vec<u8>>;

fn program(files: &Drive, title: &str) -> Res<(String, Vec<u8>)> {
    let mut best = None;
    let title = title.to_ascii_uppercase().replace([' ', '-'], "");
    for (path, data) in files {
        let name = path.rsplit('/').next().unwrap();
        let stem = name.split('.').next().unwrap();
        if name.ends_with(".BAT") && data.len() < 65536 {
            for line in String::from_utf8_lossy(data).lines() {
                let cmd = norm(
                    line.trim_start_matches('@')
                        .split_whitespace()
                        .next()
                        .unwrap_or(""),
                );
                // Game-specific batch files often supply the BASIC program name.
                let interpreter = match cmd.split('.').next() {
                    Some("BASICA" | "GWBASIC") => line.split_whitespace().nth(1).is_some(),
                    Some("QBASIC") => line.split_whitespace().any(|a| a.eq_ignore_ascii_case("/RUN")),
                    _ => false,
                };
                if !cmd.is_empty() && (interpreter
                    || ["START", "RUN", "GO", "PLAY", "GAME", "AUTOEXEC"].contains(&stem))
                {
                    let dir = path.rsplit_once('/').map(|(d, _)| d);
                    if let Some(key) = files.keys().filter(|k| {
                        executable(k)
                            && k.rsplit('/')
                                .next()
                                .is_some_and(|s| s == cmd || s.split('.').next() == Some(&cmd))
                    }).max_by_key(|k| k.rsplit_once('/').map(|(d, _)| d) == dir) {
                        // Supply arguments through the DOS PSP, never through a host shell.
                        let args = line
                            .trim()
                            .split_once(char::is_whitespace)
                            .map_or("", |(_, tail)| tail.trim());
                        let tail = if args.is_empty() {
                            vec![]
                        } else {
                            format!(" {args}").into_bytes()
                        };
                        return Ok((key.clone(), tail));
                    }
                }
            }
        }
        if !executable(name) || data.is_empty() {
            continue;
        }
        let utility = [
            "SETUP", "INSTALL", "CONFIG", "HELP", "README", "SOUND", "DOS4GW", "CWSDPMI", "UNPACK",
            "PKUNZIP", "INTRO", "MOUSE", "SETSOUND", "DEMO", "HIMEM", "BRUN", "DOS4G", "RTM",
            "DPMI", "UNINST",
        ]
        .iter()
        .any(|u| stem.starts_with(u));
        let score = (
            !utility,
            title.starts_with(stem) && stem.len() >= 2,
            matches!(stem, "GAME" | "PLAY" | "START" | "RUN" | "GO"),
            data.len(),
        );
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, path.clone()))
        }
    }
    best.map(|(_, p)| (p, vec![]))
        .ok_or("No DOS COM or EXE program found".into())
}
#[derive(Serialize, Deserialize, Default)]
pub struct Machine {
    r: [u16; 8],
    high: [u16; 8],
    s: [u16; 4],
    ip: u16,
    flags: u16,
    mem: Vec<u8>,
    files: Drive,
    handles: BTreeMap<u16, (String, usize)>,
    cwd: String,
    dta: usize,
    blocks: BTreeMap<u16, u16>,
    search: Vec<String>,
    name: String,
    id: u32,
    pub frames: u64,
    cycles: u64,
    pub exited: bool,
    launches: u8,
    waiting: bool,
    video: video::Video,
    mouse: [u16; 3],
    bounds: [u16; 4],
    keys: VecDeque<u16>,
    scans: VecDeque<u8>,
    ports: Vec<u8>,
    pit: u16,
    hi: bool,
    phase: u32,
    ticks: u32,
    timer: u32,
    pub fault: Option<String>,
    #[serde(skip)]
    sound: sound::Sound,
    #[serde(skip)]
    address32: bool,
    #[serde(skip)]
    hw: hardware::Hardware,
    #[serde(skip)]
    fs: u16,
    #[serde(skip)]
    gs: u16,
    #[serde(skip)]
    fpu: fpu::Fpu,
    #[serde(skip)]
    pit2: sound::PitRead,
}
impl Machine {
    /// Cheap catalog check without extracting the archive or running code.
    pub fn candidate(path: &Path) -> bool {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_uppercase();
        if executable(&name) {
            return true;
        }
        if !name.ends_with(".ZIP")
            || [
                "[TRAINER",
                "[CHEAT",
                "[DOCUMENTATION",
                "[HINT",
                "[CRACK",
                "[PATCH",
                "[MANUAL",
                "[APPLICATION",
                "[WALKTHROUGH",
                "[DOSBOX PATCH",
                "[TSR",
                "[EDITOR",
                ", ADDON]",
            ]
            .iter()
            .any(|tag| name.contains(tag))
        {
            return false;
        }
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };
        let Ok(mut zip) = zip::ZipArchive::new(file) else {
            return false;
        };
        if zip.len() > 8192 {
            return false;
        }
        let mut size = 0u64;
        let mut found = false;
        for i in 0..zip.len() {
            let Ok(entry) = zip.by_index(i) else {
                return false;
            };
            if entry.is_dir() || entry.enclosed_name().is_none() {
                continue;
            }
            size = size.saturating_add(entry.size());
            if size > LIMIT as u64 {
                return false;
            }
            if entry.name().is_ok_and(|n| executable(&norm(&n))) {
                found = true
            }
        }
        found
    }
    pub fn load(path: &Path) -> Res<Self> {
        let mut files = Drive::new();
        let title = path.file_name().unwrap_or_default().to_string_lossy();
        let mut room = LIMIT;
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            let mut z = zip::ZipArchive::new(std::fs::File::open(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            if z.len() > 8192 {
                return Err("Too many files in DOS archive".into());
            }
            for i in 0..z.len() {
                let f = z.by_index(i).map_err(|e| e.to_string())?;
                if f.is_dir() || f.enclosed_name().is_none() {
                    continue;
                }
                let key = norm(&f.name().map_err(|e| e.to_string())?);
                let mut data = Vec::new();
                f.take(room as u64 + 1)
                    .read_to_end(&mut data)
                    .map_err(|e| e.to_string())?;
                room = room
                    .checked_sub(data.len())
                    .ok_or("DOS volume exceeds 64 MiB")?;
                files.insert(key, data);
            }
        } else {
            let mut data = Vec::new();
            std::fs::File::open(path)
                .map_err(|e| e.to_string())?
                .take(LIMIT as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|e| e.to_string())?;
            if data.len() > LIMIT {
                return Err("File too large".into());
            }
            files.insert(norm(&title), data);
        }
        let (name, tail) = program(&files, &title)?;
        let mut hash = crc32fast::Hasher::new();
        for (key, bytes) in &files {
            hash.update(key.as_bytes());
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        let mut m = Self::boot(files, name)?;
        m.id = hash.finalize();
        let base = addr(PSP, 128);
        let len = tail.len().min(126);
        m.mem[base] = len as u8;
        m.mem[base + 1..base + 1 + len].copy_from_slice(&tail[..len]);
        m.mem[base + 1 + len] = 13;
        Ok(m)
    }
    pub fn from_bytes(name: &str, bytes: Vec<u8>) -> Res<Self> {
        let n = norm(name);
        Self::boot([(n.clone(), bytes)].into(), n)
    }
    fn boot(files: Drive, name: String) -> Res<Self> {
        let data = files.get(&name).ok_or("Missing executable")?;
        let mut m = Machine {
            mem: vec![0; 1 << 20],
            ports: vec![0; 65536],
            flags: IF | 2,
            s: [PSP; 4],
            ip: 256,
            dta: addr(PSP, 128),
            id: crc32fast::hash(data),
            name: name.clone(),
            cwd: name
                .rsplit_once('/')
                .map_or(String::new(), |(d, _)| d.to_owned()),
            ..Default::default()
        };
        m.mode(3);
        m.put(0x410, 0x23);
        m.put(0x413, 640);
        m.put(0x41a, 30);
        m.put(0x41c, 30);
        m.mem[0x475] = 1;
        for i in 0..256 {
            m.put(i * 4, i as u16);
            m.put(i * 4 + 2, 0xf000);
            m.mem[0xf0000 + i] = 0xcf;
        }
        // Mouse detection rejects a bare IRET. The CPU dispatches this ROM stub.
        m.mem[0xf0033] = 0x90;
        m.put(0x67 * 4 + 2, 0xf100);
        m.mem[0xf100a..0xf1012].copy_from_slice(b"EMMXXXX0");
        m.mem[0xffffe] = 0xfc;
        let p = addr(PSP, 0);
        m.put(p, 0x20cd);
        m.put(p + 2, 0xa000);
        m.put(p + 44, PSP - 0x100);
        m.put(p + 0x32, 20);
        m.put(p + 0x34, 0x18);
        m.put(p + 0x36, PSP);
        m.mem[p+0x18..p+0x2c].fill(0xff);
        m.mem[p+0x18..p+0x1d].copy_from_slice(&[0,1,2,3,4]);
        m.mem[p + 129] = 13;
        let env = format!(
            "COMSPEC=C:\\COMMAND.COM\0BLASTER=A220 I5 D1 T3\0PATH=C:\\\0\0\x01\0C:\\{}\0",
            name.replace('/', "\\")
        );
        if env.len() > 4096 {
            return Err("Invalid DOS name".into());
        }
        m.mem[p - 4096..p - 4096 + env.len()].copy_from_slice(env.as_bytes());
        m.blocks.insert(PSP, 0xa000 - PSP);
        m.r[SP] = 0xfffe;
        if data.starts_with(b"MZ") || data.starts_with(b"ZM") {
            if data.len() < 28 {
                return Err("Truncated MZ".into());
            }
            let w = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]) as usize;
            let start = w(8) * 16;
            let end = (w(4) * 512).saturating_sub((512 - w(2) % 512) % 512);
            if start < 28
                || end <= start
                || end > data.len()
                || end - start > 0x8ff00
                || w(24) + w(6) * 4 > data.len()
            {
                return Err("Invalid or oversized DOS image".into());
            }
            if data.len() >= 64 {
                let pe = u32::from_le_bytes(data[60..64].try_into().unwrap()) as usize;
                if data.get(pe..pe + 2) == Some(b"PE") {
                    return Err("Windows executable".into());
                }
            }
            m.mem[p + 256..p + 256 + end - start].copy_from_slice(&data[start..end]);
            let base = PSP + 16;
            m.s[CS] = base.wrapping_add(w(22) as u16);
            m.ip = w(20) as u16;
            m.s[SS] = base.wrapping_add(w(14) as u16);
            m.r[SP] = w(16) as u16;
            for j in 0..w(6) {
                let i = w(24) + 4 * j;
                let a = p + 256 + w(i + 2) * 16 + w(i);
                if a + 1 >= 0xa0000 {
                    return Err("MZ relocation outside RAM".into());
                }
                m.put(a, m.word(a).wrapping_add(base));
            }
        } else {
            if data.is_empty() || data.len() > 0xff00 {
                return Err("Invalid DOS COM image".into());
            }
            m.mem[p + 256..p + 256 + data.len()].copy_from_slice(data);
        }
        m.files = files;
        Ok(m)
    }
    pub fn save_state(&self) -> Vec<u8> {
        let mut out = b"ABOX\x04".to_vec();
        bincode::serialize_into(&mut out, &(self, &self.sound, &self.hw, &self.fpu)).unwrap();
        out
    }
    pub fn load_state(&mut self, bytes: &[u8]) -> Res<()> {
        let options = bincode::DefaultOptions::new().with_fixint_encoding().with_limit(96 << 20);
        let state: Self = if let Some(data) = bytes.strip_prefix(b"ABOX\x04") {
            let (mut state, sound, hw, fpu): (Self, sound::Sound, hardware::Hardware, fpu::Fpu) =
                options.deserialize(data).map_err(|e| e.to_string())?;
            if !sound.valid() || !hw.valid() || !fpu.valid() {
                return Err("Invalid DOS device state".into());
            }
            state.sound = sound;
            state.hw = hw;
            state.fpu = fpu;
            state
        } else if let Some(data) = bytes.strip_prefix(b"ABOX\x03") {
            let (mut state, sound, hw): (Self, sound::Sound, hardware::Hardware) =
                options.deserialize(data).map_err(|e| e.to_string())?;
            if !sound.valid() || !hw.valid() { return Err("Invalid DOS device state".into()); }
            state.sound = sound;
            state.hw = hw;
            state
        } else if let Some(data) = bytes.strip_prefix(b"ABOX\x02") {
            let (mut state, sound): (Self, sound::Sound) = options.deserialize(data).map_err(|e| e.to_string())?;
            if !sound.valid() { return Err("Invalid DOS audio state".into()); }
            state.sound = sound;
            state
        } else {
            options.deserialize(bytes.strip_prefix(b"ABOX\x01").ok_or("Invalid AruanBox state")?)
                .map_err(|e| e.to_string())?
        };
        if state.id != self.id
            || state.files.len() > 8192
            || state.mem.len() != 1 << 20
            || state.ports.len() != 65536
            || !state.video.valid()
            || state.dta >= 1 << 20
            || state.timer >= 48000 * 65536u32
            || state.frames == u64::MAX
            || state.handles.values().any(|(_, pos)| *pos > LIMIT)
            || state
                .handles
                .values()
                .any(|(n, _)| !n.starts_with('\x01') && !state.files.contains_key(n))
        {
            return Err("Incompatible AruanBox state".into());
        }
        *self = state;
        Ok(())
    }
    /// Devices that produced nonzero samples since boot (speaker, FM, PCM).
    pub fn audio_sources(&self) -> u8 { self.sound.sources }
    pub fn debug_report(&self) -> String {
        format!(
            "{} frame {} mode {:02x} {:04x}:{:04x} regs {:04x?} segments {:04x?} flags {:04x} waiting {} exit {} fault {:?}\n{}",
            self.name,
            self.frames,
            self.video.mode,
            self.s[CS],
            self.ip,
            self.r,
            self.s,
            self.flags,
            self.waiting,
            self.exited,
            self.fault,
            format_args!("sound {:03b} next {:02x?}\n{}", self.audio_sources(), std::array::from_fn::<_, 8, _>(|i|
                self.mem[addr(self.s[CS], self.ip.wrapping_add(i as u16))]), self.text())
        )
    }
    /// Absolute position in the visible frame, independent of host scaling.
    pub fn pointer(&mut self, x: f32, y: f32, buttons: u8) {
        let coord = |p: f32, min: u16, max: u16| {
            (min as f32 + p.clamp(0., 1.) * (max as f32 - min as f32)).round() as u16
        };
        self.mouse = [
            coord(x, self.bounds[0], self.bounds[1]),
            coord(y, self.bounds[2], self.bounds[3]),
            (buttons & 7) as u16,
        ];
    }
    pub fn release_pointer(&mut self) {
        self.mouse[2] = 0;
    }
    pub fn key(&mut self, scan: u8, ascii: u8, pressed: bool) {
        if self.scans.len() < 64 {
            self.scans.push_back(scan | if pressed { 0 } else { 128 })
        }
        let shift = match scan {
            29 => 4,
            42 => 2,
            54 => 1,
            56 => 8,
            _ => 0,
        };
        if pressed {
            self.mem[0x417] |= shift
        } else {
            self.mem[0x417] &= !shift
        }
        if shift == 0 && pressed && self.keys.len() < 16 {
            self.keys.push_back(u16::from_be_bytes([scan, ascii]));
        }
    }
    pub fn run_frame(&mut self, audio: &mut Vec<i16>) {
        audio.clear();
        self.waiting = false;
        for _ in 0..800 {
            if !self.exited && self.fault.is_none() && !self.waiting {
                for _ in 0..100 {
                    if self.flags & IF != 0 && !self.scans.is_empty() {
                        if self.word(38) != 0xf000 && self.ports[0x60] == 0 {
                            self.ports[0x60] = self.scans.pop_front().unwrap();
                            self.invoke(9);
                        } else if self.word(38) == 0xf000 {
                            self.ports[0x60] = self.scans.pop_front().unwrap();
                        }
                    }
                    self.cycles = self.cycles.wrapping_add(1);
                    if let Err(e) = self.step() {
                        self.fault = Some(e);
                        break;
                    }
                    if self.waiting || self.exited {
                        break;
                    }
                }
            }
            self.timer += 1193182;
            self.pit2.advance(self.pit);
            if self.timer >= 48000 * 65536u32 {
                self.timer -= 48000 * 65536u32;
                self.ticks = self.ticks.wrapping_add(1);
                self.put(0x46c, self.ticks as u16);
                self.put(0x46e, (self.ticks >> 16) as u16);
            }
            if self.sound.timer_tick() && self.flags & IF != 0 && !self.exited && self.fault.is_none() {
                for n in [8, 0x1c] {
                    if self.word(n * 4 + 2) != 0xf000 {
                        self.invoke(n as u8);
                        self.waiting = false;
                        break;
                    }
                }
            }
            let period = 48000
                * if self.pit == 0 {
                    65536
                } else {
                    self.pit as u32
                };
            self.phase = self.phase.wrapping_add(1193182) % period;
            let v = if self.ports[0x61] & 3 != 3 {
                0
            } else if self.phase < period / 2 {
                3000
            } else {
                -3000
            };
            let sample = self.sound.sample(&self.mem, self.ports[0x83], v);
            audio.extend([sample, sample]);
            // IRQ5 (master PIC vector 0Dh) signals DMA block completion.
            if self.flags & IF != 0 && self.ports[0x21] & 32 == 0 && self.sound.take_irq()
                && self.word(0x0d * 4 + 2) != 0xf000 && !self.exited && self.fault.is_none() {
                self.invoke(0x0d);
                self.waiting = false;
            }
        }
        self.frames = self.frames.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_state_formats_still_load() {
        let mut m = Machine::from_bytes("A.COM", vec![0xcd, 0x20]).unwrap();
        m.run_frame(&mut Vec::new());
        // Version 3 payload: machine + audio + video hardware, no FPU.
        let mut v3 = b"ABOX\x03".to_vec();
        bincode::serialize_into(&mut v3, &(&m, &m.sound, &m.hw)).unwrap();
        let mut target = Machine::from_bytes("A.COM", vec![0xcd, 0x20]).unwrap();
        target.load_state(&v3).unwrap();
        assert_eq!(target.frames, 1);
        // Version 4 keeps the FPU block and reads back identically.
        let v4 = target.save_state();
        assert!(v4.starts_with(b"ABOX\x04"));
        let mut other = Machine::from_bytes("A.COM", vec![0xcd, 0x20]).unwrap();
        other.load_state(&v4).unwrap();
        assert_eq!(other.save_state(), v4);
    }
}
