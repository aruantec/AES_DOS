use super::*;
use std::cell::Cell;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Hardware {
    pub svga: Svga,
    pages: BTreeMap<u16, Vec<u8>>,
    mapping: [Option<(u16, u16)>; 4],
    pub vga: Registers,
}
impl Hardware {
    pub fn valid(&self) -> bool {
        self.pages.values().all(|v| v.len() % PAGE == 0)
            && self.pages.values().map(Vec::len).sum::<usize>() <= PAGE * 512
            && self.mapping.iter().flatten().all(|(id, page)| {
                self.pages
                    .get(id)
                    .is_some_and(|p| (*page as usize) < p.len() / PAGE)
            })
            && (if self.svga.mode == 0 {
                self.svga.ram.is_empty() && self.svga.bank == 0
            } else {
                self.svga
                    .size()
                    .is_some_and(|(w, h)| self.svga.start <= 1048576 - w * h)
                    && self.svga.bank < 16
                    && self.svga.ram.len() == 1048576
            })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Registers {
    pub gc: [u8; 16],
    pub crtc: [u8; 32],
    pub seq: [u8; 8],
    pub latch: Cell<[u8; 4]>,
}
impl Default for Registers {
    fn default() -> Self {
        let mut r = Self {
            gc: [0; 16],
            crtc: [0; 32],
            seq: [0; 8],
            latch: Cell::default(),
        };
        r.gc[7] = 15;
        r.gc[8] = 255;
        r.seq[4] = 8;
        r
    }
}
impl Registers {
    pub fn start(&self) -> usize {
        u16::from_be_bytes([self.crtc[12], self.crtc[13]]) as usize
    }
    pub fn read(&self, planes: &[u8], offset: usize, plane: u8) -> u8 {
        let bytes = std::array::from_fn(|i| planes[i * 65536 + offset]);
        self.latch.set(bytes);
        if self.gc[5] & 8 == 0 {
            return bytes[plane as usize];
        }
        let mut matches = 255;
        for (i, b) in bytes.iter().enumerate() {
            if self.gc[7] & (1 << i) != 0 {
                matches &= if self.gc[2] & (1 << i) != 0 { *b } else { !*b };
            }
        }
        matches
    }
    pub fn write(&self, planes: &mut [u8], offset: usize, map: u8, v: u8) {
        let mode = self.gc[5] & 3;
        let rotated = v.rotate_right((self.gc[3] & 7) as u32);
        let mask = if mode == 3 {
            self.gc[8] & rotated
        } else {
            self.gc[8]
        };
        for (i, old) in self.latch.get().into_iter().enumerate() {
            let bit = 1 << i;
            if map & bit == 0 {
                continue;
            }
            let dst = &mut planes[i * 65536 + offset];
            if mode == 1 {
                *dst = old;
                continue;
            }
            let data = match mode {
                0 if self.gc[1] & bit == 0 => rotated,
                2 => {
                    if v & bit != 0 {
                        255
                    } else {
                        0
                    }
                }
                _ => {
                    if self.gc[0] & bit != 0 {
                        255
                    } else {
                        0
                    }
                }
            };
            let result = match (self.gc[3] >> 3) & 3 {
                1 => data & old,
                2 => data | old,
                3 => data ^ old,
                _ => data,
            };
            *dst = (result & mask) | (old & !mask);
        }
    }
}

const PAGE: usize = 16384;
impl Machine {
    fn map_page(&mut self, slot: usize, target: Option<(u16, u16)>) {
        let start = 0xe0000 + slot * PAGE;
        let window = &mut self.mem[start..start + PAGE];
        if let Some((id, page)) = self.hw.mapping[slot] {
            let at = page as usize * PAGE;
            self.hw.pages.get_mut(&id).unwrap()[at..at + PAGE].copy_from_slice(window);
        }
        if let Some((id, page)) = target {
            let at = page as usize * PAGE;
            window.copy_from_slice(&self.hw.pages[&id][at..at + PAGE]);
        }
        self.hw.mapping[slot] = target;
    }
    pub fn ems(&mut self) {
        let id = self.r[DX];
        let count = self.r[BX] as usize;
        let free = 512
            - self
                .hw
                .pages
                .values()
                .map(|p| p.len() / PAGE)
                .sum::<usize>();
        let slot = self.get8(0) as usize;
        let status = match self.get8(4) {
            0x40 => 0,
            0x41 => {
                self.r[BX] = 0xe000;
                0
            }
            0x42 => {
                self.r[BX] = free as u16;
                self.r[DX] = 512;
                0
            }
            0x43 if count == 0 => 0x89,
            0x43 if count > free => 0x88,
            0x43 => {
                let Some(key) = (1..=513).find(|k| !self.hw.pages.contains_key(k)) else {
                    self.set8(4, 0x85);
                    return;
                };
                self.hw.pages.insert(key, vec![0; count * PAGE]);
                self.r[DX] = key;
                0
            }
            0x44 if slot >= 4 => 0x8b,
            0x44 if count == 65535 => {
                self.map_page(slot, None);
                0
            }
            0x44 | 0x45 | 0x4c if !self.hw.pages.contains_key(&id) => 0x83,
            0x44 if count >= self.hw.pages[&id].len() / PAGE => 0x8a,
            0x44 => {
                self.map_page(slot, Some((id, count as u16)));
                0
            }
            0x45 => {
                for i in 0..4 {
                    if self.hw.mapping[i].is_some_and(|p| p.0 == id) {
                        self.map_page(i, None)
                    }
                }
                self.hw.pages.remove(&id);
                0
            }
            0x51 if !self.hw.pages.contains_key(&id) => 0x83,
            0x51 if count > free + self.hw.pages[&id].len() / PAGE => 0x88,
            0x51 => {
                for i in 0..4 {
                    if self.hw.mapping[i]
                        .is_some_and(|(key, page)| key == id && page as usize >= count)
                    {
                        self.map_page(i, None)
                    }
                }
                self.hw.pages.get_mut(&id).unwrap().resize(count * PAGE, 0);
                self.r[BX] = count as u16;
                0
            }
            0x46 => {
                self.set8(0, 0x40);
                0
            }
            0x4b => {
                self.r[BX] = self.hw.pages.len() as u16;
                0
            }
            0x4c => {
                self.r[BX] = (self.hw.pages[&id].len() / PAGE) as u16;
                0
            }
            _ => 0x84,
        };
        self.set8(4, status);
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Svga {
    pub mode: u16,
    pub ram: Vec<u8>,
    pub bank: u16,
    pub start: usize,
}
const MODES: [(u16, usize, usize); 4] = [
    (0x100, 640, 400),
    (0x101, 640, 480),
    (0x103, 800, 600),
    (0x105, 1024, 768),
];
impl Svga {
    pub fn size(&self) -> Option<(usize, usize)> {
        MODES.iter().find(|m| m.0 == self.mode).map(|m| (m.1, m.2))
    }
}
impl Machine {
    pub fn vesa(&mut self) {
        let a = addr(self.s[ES], self.r[DI]);
        let mode = self.r[BX] & 0x3fff;
        let op = self.get8(0);
        self.r[AX] = 0x014f;
        match op {
            0 if a + 256 <= self.mem.len() => {
                self.mem[a..a + 256].fill(0);
                self.mem[a..a + 4].copy_from_slice(b"VESA");
                self.put(a + 4, 0x102);
                self.put(a + 6, 0x120);
                self.put(a + 8, 0xf100);
                self.mem[0xf1120..0xf1129].copy_from_slice(b"AruanDOS\0");
                self.put(a + 14, 0x100);
                self.put(a + 16, 0xf100);
                self.put(a + 18, 16);
                for (i, m) in MODES.iter().enumerate() {
                    self.put(0xf1100 + i * 2, m.0)
                }
                self.put(0xf1100 + MODES.len() * 2, 65535);
            }
            1 if a + 256 <= self.mem.len() => {
                let Some(&(_, w, h)) = MODES.iter().find(|m| m.0 == self.r[CX]) else {
                    return;
                };
                self.mem[a..a + 256].fill(0);
                // VBE WinFuncPtr, callable with CALL FAR.
                self.put(a + 12, 0x140);
                self.put(a + 14, 0xf100);
                self.mem[0xf1140..0xf1146].copy_from_slice(&[0xb8, 5, 0x4f, 0xcd, 0x10, 0xcb]);
                for (off, v) in [
                    (0, 0x1b),
                    (2, 7),
                    (4, 64),
                    (6, 64),
                    (8, 0xa000),
                    (16, w),
                    (18, w),
                    (20, h),
                    (22, 0x1008),
                    (24, 0x0801),
                    (26, 0x0401),
                    (28, 64),
                ] {
                    self.put(a + off, v as u16);
                }
            }
            2 if matches!(mode, 3 | 0x13) => self.mode(mode as u8),
            2 if self.r[BX] & 0x4000 == 0 && MODES.iter().any(|m| m.0 == mode) => {
                self.mode(19);
                self.hw.svga = Svga {
                    mode,
                    ram: vec![0; 1048576],
                    bank: 0,
                    start: 0,
                };
            }
            3 => {
                self.r[BX] = if self.hw.svga.mode == 0 {
                    self.video.mode as u16
                } else {
                    self.hw.svga.mode
                }
            }
            5 if self.hw.svga.mode != 0 && self.r[BX] == 0 && self.r[DX] < 16 => {
                let v = &mut self.hw.svga;
                let window = &mut self.mem[0xa0000..0xb0000];
                v.ram
                    .chunks_exact_mut(65536)
                    .nth(v.bank as usize)
                    .unwrap()
                    .copy_from_slice(window);
                v.bank = self.r[DX];
                window.copy_from_slice(&v.ram[v.bank as usize * 65536..][..65536]);
            }
            7 if self.hw.svga.mode != 0 => {
                let (w, h) = self.hw.svga.size().unwrap();
                if self.r[BX] == 1 {
                    self.r[CX] = (self.hw.svga.start % w) as u16;
                    self.r[DX] = (self.hw.svga.start / w) as u16;
                } else if matches!(self.r[BX], 0 | 128) {
                    let start = self.r[DX] as usize * w + self.r[CX] as usize;
                    if start + w * h > 1048576 {
                        return;
                    }
                    self.hw.svga.start = start;
                } else {
                    return;
                }
            }
            5 if self.hw.svga.mode != 0 && self.r[BX] == 256 => self.r[DX] = self.hw.svga.bank,
            _ => return,
        }
        self.r[AX] = 0x4f;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn guest() -> Machine {
        Machine::from_bytes("VIDEO.COM", vec![0xcd, 0x20]).unwrap()
    }

    #[test]
    fn latch_copy_and_mask_preserve_neighbor_pixels() {
        let mut m = guest();
        m.mode(13);
        m.vwrite(0xa0000, 0x80);
        m.vread(0xa0000);
        m.out(0x3ce, 0x4008, true);
        m.out(0x3ce, 0x0205, true);
        m.vwrite(0xa0000, 1);
        m.vread(0xa0000);
        m.out(0x3ce, 0x0105, true);
        m.vwrite(0xa0001, 0);
        let mut pixels = vec![];
        m.render(&mut pixels);
        assert_eq!(&pixels[..8], &pixels[8..16]);
        assert_eq!(pixels[0], 0xffffff);
        assert_eq!(pixels[1], 0xaa);
        assert!(pixels.iter().filter(|&&c| c != 0).count() == 4);
    }

    #[test]
    fn mode_x_start_stride_and_state() {
        let mut m = guest();
        m.mode(19);
        m.out(0x3c4, 0x0404, true);
        m.out(0x3d4, 0x2a13, true);
        m.out(0x3d4, 0x010c, true);
        m.out(0x3c4, 0x0402, true);
        m.vwrite(0xa0100 + 84, 15);
        let save = m.save_state();
        m.mode(3);
        m.load_state(&save).unwrap();
        let mut pixels = vec![];
        m.render(&mut pixels);
        assert_eq!(pixels[322], 0xffffff);
        assert_eq!(pixels.iter().filter(|&&c| c != 0).count(), 1);
    }

    #[test]
    fn bank_switch_and_ems_persist() {
        let mut m = guest();
        m.r[BX] = 0x101;
        m.r[AX] = 0x4f02;
        m.vesa();
        m.vwrite(0xa0000, 15);
        m.r[AX] = 0x4f05;
        m.r[BX] = 0;
        m.r[DX] = 1;
        m.vesa();
        m.vwrite(0xa0000, 1);
        m.r[AX] = 0x4300;
        m.r[BX] = 2;
        m.int(0x67).unwrap();
        for page in [0, 1] {
            m.r[AX] = 0x4400;
            m.r[BX] = page;
            m.int(0x67).unwrap();
            m.mem[0xe0000] = 42 + page as u8;
        }
        let state = m.save_state();
        m.mode(3);
        m.load_state(&state).unwrap();
        let mut pixels = vec![];
        m.render(&mut pixels);
        assert_eq!(pixels.len(), 640 * 480);
        assert_eq!(pixels[0], 0xffffff);
        assert_eq!(pixels[65536], 0xaa);
        assert_eq!(m.mem[0xe0000], 43);
        m.r[AX] = 0x4400;
        m.r[BX] = 0;
        m.int(0x67).unwrap();
        assert_eq!(m.mem[0xe0000], 42);
    }
}
