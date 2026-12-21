use super::*;
const EGA: [u32; 16] = [
    0, 0xaa, 0xaa00, 0xaaaa, 0xaa0000, 0xaa00aa, 0xaa5500, 0xaaaaaa, 0x555555, 0x5555ff, 0x55ff55,
    0x55ffff, 0xff5555, 0xff55ff, 0xffff55, 0xffffff,
];
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Video {
    pub mode: u8,
    pal: Vec<u32>,
    dac: usize,
    page: u8,
    planes: Vec<u8>,
    map: u8,
    read: u8,
}
impl Video {
    pub fn valid(&self) -> bool {
        self.pal.len() == 256
            && self.planes.len() == 262144
            && self.page < 8
            && self.read < 4
            && self.dac < 768
    }
    fn planar(&self) -> bool {
        matches!(self.mode, 0xd..=0x12)
    }
    fn cols(&self) -> usize {
        if matches!(self.mode, 0 | 1 | 4 | 5 | 13 | 19) {
            40
        } else {
            80
        }
    }
    fn base(&self) -> usize {
        if self.mode == 7 { 0xb0000 } else { 0xb8000 }
    }
    fn page(&self, p: u8) -> usize {
        self.base() + (p as usize & 7) * self.cols() * 512 / 10
    }
    fn glyph(ch: u8) -> [u8; 8] {
        crate::font::GLYPHS[ch as usize]
    }
}
impl Machine {
    pub(crate) fn mode(&mut self, n: u8) {
        let mut pal = vec![0; 256];
        pal[..16].copy_from_slice(&EGA);
        for (i, p) in pal.iter_mut().enumerate().skip(16) {
            let v = i as u32 - 16;
            *p = if v < 16 {
                v * 0x111111
            } else {
                let j = v - 16;
                (j / 36 % 6 * 51) << 16 | (j / 6 % 6 * 51) << 8 | j % 6 * 51
            }
        }
        self.video = Video {
            mode: n & 127,
            pal,
            planes: vec![0; 262144],
            map: 15,
            ..Default::default()
        };
        self.hw.svga = Default::default();
        self.hw.vga = Default::default();
        self.hw.vga.crtc[19] = if self.video.mode == 13 {20} else {40};
        self.bounds = [0, 639, 0, self.dimensions().1 as u16 - 1];
        self.mem[0x449] = n & 127;
        self.put(0x44a, self.video.cols() as u16);
        self.put(0x44c, match self.video.mode {13=>8192,14=>16384,15|16=>32768,17|18=>38400,19=>64000,_ if self.video.cols()==40=>2048,_=>4096});
        self.mem[0x450..0x461].fill(0);
        self.mem[0x484] = 24;
        self.put(0x463, 0x3d4);
        if n & 128 == 0 {
            self.mem[0xa0000..0xc0000].fill(0);
            if matches!(n, 0..=3 | 7) {
                for pair in
                    self.mem[self.video.base()..self.video.base() + 32768].chunks_exact_mut(2)
                {
                    pair.copy_from_slice(&[32, 7])
                }
            }
        }
        for ch in 0..256 {
            for (j, row) in Video::glyph(ch as u8).iter().enumerate() {
                self.mem[0xf8000 + ch * 8 + j] = row.reverse_bits()
            }
        }
        self.put(0x43 * 4, 0);
        self.put(0x43 * 4 + 2, 0xf800);
    }
    fn unchained(&self) -> bool {
        self.video.mode == 19 && self.hw.vga.seq[4] & 8 == 0
    }
    pub(crate) fn vread(&self, a: usize) -> u8 {
        if (0xa0000..0xb0000).contains(&a) && (self.video.planar() || self.unchained()) {
            self.hw.vga.read(&self.video.planes, a & 65535, self.video.read)
        } else {
            self.mem[a & 0xfffff]
        }
    }
    pub(crate) fn vwrite(&mut self, a: usize, v: u8) {
        if (0xa0000..0xb0000).contains(&a) && (self.video.planar() || self.unchained()) {
            self.hw.vga.write(&mut self.video.planes, a & 65535, self.video.map, v);
        } else {
            self.mem[a & 0xfffff] = v
        }
    }
    pub(crate) fn out(&mut self, port: u16, v: u16, w: bool) {
        let x = v as u8;
        let old = self.ports[port as usize];
        self.ports[port as usize] = x;
        match port {
            0x3c5 if self.ports[0x3c4] == 2 => self.video.map = x,
            0x3cf if self.ports[0x3ce] == 4 => self.video.read = x & 3,
            0x3c5 => {
                let was_unchained = self.unchained();
                self.hw.vga.seq[(self.ports[0x3c4]&7) as usize] = x;
                if was_unchained != self.unchained() {
                    for i in 0..65536 {
                        let j = (i%4)*65536 + i/4;
                        if was_unchained { self.mem[0xa0000+i] = self.video.planes[j]; }
                        else { self.video.planes[j] = self.mem[0xa0000+i]; }
                    }
                }
            }
            0x3cf => self.hw.vga.gc[(self.ports[0x3ce]&15) as usize] = x,
            0x3d5 => self.hw.vga.crtc[(self.ports[0x3d4]&31) as usize] = x,
            0x3c8 => self.video.dac = x as usize * 3,
            0x3c9 => {
                let i = self.video.dac;
                let k = 16 - i % 3 * 8;
                self.video.pal[i / 3] =
                    (self.video.pal[i / 3] & !(255 << k)) | (((x as u32 & 63) * 255 / 63) << k);
                self.video.dac = (i + 1) % 768
            }
            0x43 if x >> 6 == 2 => {
                self.hi = false;
                let access = (x >> 4) & 3;
                if access == 0 {
                    self.pit2.latch();
                } else {
                    self.pit2.access = access;
                    self.pit2.read_hi = false;
                }
            }
            0x40 | 0x43 | 2 | 3 | 0xa..=0xc | 0x220..=0x22f | 0x388..=0x389 => self.sound.write(port, x, old),
            0x42 => {
                let full = self.pit2.access == 3;
                self.pit = if self.hi {
                    (self.pit & 255) | ((x as u16) << 8)
                } else {
                    (self.pit & 0xff00) | x as u16
                };
                self.hi = !self.hi;
                if !full || !self.hi {
                    self.pit2.reload(self.pit)
                }
            }
            _ => (),
        }
        if w {
            self.out(port.wrapping_add(1), v >> 8, false)
        }
    }
    pub(crate) fn input(&mut self, p: u16) -> u16 {
        match p {
            0x3c5 if self.ports[0x3c4]==2 => self.video.map as u16,
            0x3cf if self.ports[0x3ce]==4 => self.video.read as u16,
            0x3c5 => self.hw.vga.seq[(self.ports[0x3c4]&7) as usize] as u16,
            0x3cf => self.hw.vga.gc[(self.ports[0x3ce]&15) as usize] as u16,
            0x3d5 => self.hw.vga.crtc[(self.ports[0x3d4]&31) as usize] as u16,
            0x3da | 0x3ba => {
                ((self.cycles / 8) & 1) as u16 | if self.cycles % 80000 > 74000 { 8 } else { 0 }
            }
            0x40 => self.sound.pit_read() as u16,
            0x42 => self.pit2.read() as u16,
            0x60 => {
                let v = self.ports[96];
                self.ports[96] = 0;
                v as u16
            }
            0x64 => (self.ports[96] != 0) as u16,
            2 | 3 | 0x220 | 0x228 | 0x22a | 0x22c | 0x22e | 0x388 => self.sound.read(p) as u16,
            0x201 => 0xf0,
            _ => self.ports[p as usize] as u16,
        }
    }
    pub(crate) fn tty(&mut self, c: u8) {
        let p = self.video.page;
        let a = 0x450 + p as usize * 2;
        let cols = self.video.cols();
        let base = self.video.page(p);
        let mut x = self.mem[a] as usize % cols;
        let mut y = (self.mem[a + 1] as usize).min(24);
        match c {
            7 => (),
            8 => x = x.saturating_sub(1),
            13 => x = 0,
            10 => y += 1,
            _ => {
                self.character(p, x + y * cols, c, None);
                x += 1
            }
        }
        if x >= cols {
            x = 0;
            y += 1
        }
        if y >= 25 {
            y = 24;
            self.mem
                .copy_within(base + cols * 2..base + cols * 50, base);
            for j in 0..cols {
                self.put(base + (24 * cols + j) * 2, 0x720)
            }
        }
        self.put(a, (y * 256 + x) as u16)
    }
    fn character(&mut self, p: u8, i: usize, c: u8, attr: Option<u8>) {
        let cols = self.video.cols();
        if i >= cols * 25 {
            return;
        }
        if matches!(self.video.mode, 0..=3 | 7) {
            let b = self.video.page(p) + i * 2;
            self.mem[b] = c;
            if let Some(v) = attr {
                self.mem[b + 1] = v
            }
        } else {
            for (y, row) in Video::glyph(c).iter().enumerate() {
                for x in 0..8 {
                    self.pixel(
                        i % cols * 8 + x,
                        i / cols * 8 + y,
                        if row & (1 << x) != 0 {
                            attr.unwrap_or(15)
                        } else {
                            0
                        },
                    )
                }
            }
        }
    }
    fn pixel(&mut self, x: usize, y: usize, c: u8) {
        let (w, h) = self.dimensions();
        if x >= w || y >= h {
            return;
        }
        match self.video.mode {
            19 if self.hw.svga.mode!=0 && (y*w+x)>>16 != self.hw.svga.bank as usize =>
                self.hw.svga.ram[y*w+x]=c,
            19 => self.mem[0xa0000 + ((y * w + x)&65535)] = c,
            4..=6 => {
                let bits = if w == 320 { 2 } else { 1 };
                let a = 0xb8000 + y % 2 * 8192 + y / 2 * 80 + x * bits / 8;
                let shift = 8 - bits - x * bits % 8;
                let mask = (1 << bits) - 1;
                self.mem[a] = (self.mem[a] & !(mask << shift)) | ((c & mask) << shift)
            }
            13..=18 => {
                for j in 0..4 {
                    let a = j * 65536 + (y * w + x) / 8;
                    let bit = 128 >> (x % 8);
                    self.video.planes[a] =
                        (self.video.planes[a] & !bit) | if c & (1 << j) != 0 { bit } else { 0 }
                }
            }
            _ => (),
        }
    }
    pub(crate) fn bios_video(&mut self) {
        let ah = self.get8(4);
        let al = self.get8(0);
        let page = self.get8(7) & 7;
        let pos = 0x450 + page as usize * 2;
        let cols = self.video.cols();
        match ah {
            0 => self.mode(al),
            1 => self.put(0x460, self.r[CX]),
            2 => self.put(pos, self.r[DX]),
            3 => {
                self.r[DX] = self.word(pos);
                self.r[CX] = self.word(0x460)
            }
            5 => {
                self.video.page = al & 7;
                self.mem[0x462] = al & 7;
                let start = self.word(0x44c).wrapping_mul((al&7) as u16);
                self.put(0x44e,start);
                self.hw.vga.crtc[12..14].copy_from_slice(&start.to_be_bytes());
            }
            6 | 7 if !matches!(self.video.mode,0..=3|7) && al==0 => {
                let (w,h) = self.dimensions();
                let color = self.get8(7);
                let cell = h/25;
                for y in self.get8(5) as usize*cell..h.min((self.get8(6) as usize+1)*cell) {
                    for x in self.get8(1) as usize*8..w.min((self.get8(2) as usize+1)*8) {
                        self.pixel(x,y,color);
                    }
                }
            }
            6 | 7 => {
                let top = self.get8(5) as usize;
                let bottom = (self.get8(6) as usize).min(24);
                let base = self.video.page(self.video.page);
                for j in top..=bottom {
                    let y = if ah == 6 { j } else { bottom - (j - top) };
                    let src = if ah == 6 {
                        y + al as usize
                    } else {
                        y.wrapping_sub(al as usize)
                    };
                    for x in self.get8(1) as usize..=(self.get8(2) as usize).min(cols - 1) {
                        let v = if al != 0 && (top..=bottom).contains(&src) {
                            self.word(base + (src * cols + x) * 2)
                        } else {
                            32 | ((self.get8(7) as u16) << 8)
                        };
                        self.put(base + (y * cols + x) * 2, v)
                    }
                }
            }
            8..=10 => {
                let i = self.mem[pos] as usize + self.mem[pos + 1] as usize * cols;
                if ah == 8 {
                    self.r[AX] = self.word(self.video.page(page) + i * 2)
                } else {
                    for n in 0..(self.r[CX] as usize).min(cols * 25) {
                        self.character(page, i + n, al, (ah == 9).then_some(self.get8(3)))
                    }
                }
            }
            11 => self.ports[0x3d9] = self.get8(3) << 5,
            12 => self.pixel(self.r[CX] as usize, self.r[DX] as usize, al),
            14 => self.tty(al),
            15 => {
                self.r[AX] = self.video.mode as u16 | ((cols as u16) << 8);
                self.set8(7, self.video.page)
            }
            16 if al == 0x12 => {
                self.out(0x3c8, self.r[BX], false);
                for i in 0..self.r[CX].min(256) * 3 {
                    self.out(
                        0x3c9,
                        self.mem[addr(self.s[ES], self.r[DX].wrapping_add(i))] as u16,
                        false,
                    )
                }
            }
            17 if al == 48 => {
                self.s[ES] = 0xf800;
                self.r[BP] = 0;
                self.r[CX] = 8;
                self.set8(2, 24)
            }
            18 if self.get8(3) == 16 => self.r[BX] = 3,
            0x1a => {
                self.r[AX] = 26;
                self.r[BX] = 8
            }
            0x4f => self.vesa(),
            _ => (),
        }
    }
    pub fn dimensions(&self) -> (usize, usize) {
        if let Some(size) = self.hw.svga.size() {return size;}
        match self.video.mode {
            0 | 1 | 4 | 5 | 13 | 19 => (320, 200),
            15 | 16 => (640, 350),
            17 | 18 => (640, 480),
            _ => (640, 200),
        }
    }
    pub fn text(&self) -> String {
        let a = self.video.page(self.video.page);
        let cols = self.video.cols();
        self.mem[a..a + cols * 50]
            .chunks(cols * 2)
            .map(|row| {
                row.iter()
                    .step_by(2)
                    .map(|&c| if c.is_ascii_graphic() { c as char } else { ' ' })
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn render(&self, out: &mut Vec<u32>) {
        let (w, h) = self.dimensions();
        out.resize(w * h, 0);
        let base = self.video.page(self.video.page);
        if matches!(self.video.mode, 0..=3 | 7) {
            for i in 0..w / 8 * 25 {
                let a = base + 2 * i;
                let c = self.mem[a + 1];
                let fg = EGA[(c & 15) as usize];
                let bg = EGA[(c >> 4 & 7) as usize];
                for (y, b) in Video::glyph(self.mem[a]).iter().enumerate() {
                    let j = (i / (w / 8) * 8 + y) * w + i * 8 % w;
                    for x in 0..8 {
                        out[j + x] = if b & (1 << x) != 0 { fg } else { bg }
                    }
                }
            }
            return;
        }
        for (i, p) in out.iter_mut().enumerate() {
            let y = i / w;
            let x = i % w;
            let c = match self.video.mode {
                19 if self.hw.svga.mode!=0 => {
                    let i = i+self.hw.svga.start;
                    if i>>16 == self.hw.svga.bank as usize { self.mem[0xa0000+(i&65535)] }
                    else { self.hw.svga.ram[i] }
                }
                19 if self.unchained() => {
                    let offset = self.hw.vga.start() + y * self.hw.vga.crtc[19] as usize * 2 + x/4;
                    self.video.planes[(x%4)*65536+(offset&65535)]
                }
                19 => self.mem[0xa0000 + i],
                4..=6 => {
                    let bits = if w == 320 { 2 } else { 1 };
                    let a = 0xb8000 + y % 2 * 8192 + y / 2 * 80 + x * bits / 8;
                    let v = (self.mem[a] >> (8 - bits - x * bits % 8)) & ((1 << bits) - 1);
                    if bits == 1 {
                        15 * v
                    } else if v == 0 {
                        self.ports[0x3d9] & 15
                    } else {
                        2 * v + ((self.ports[0x3d9] >> 5) & 1) + 8
                    }
                }
                13..=18 => {
                    let stride = self.hw.vga.crtc[19] as usize * 2;
                    let offset = (self.hw.vga.start() + y * if stride==0 {w/8} else {stride} + x/8) & 65535;
                    let mut n = 0;
                    for j in 0..4 {
                        n |= ((self.video.planes[j * 65536 + offset] >> (7 - x % 8)) & 1) << j
                    }
                    n
                }
                _ => 0,
            };
            *p = self.video.pal[c as usize]
        }
    }
}

#[cfg(test)]
mod font_tests {
    use super::*;

    #[test]
    fn bios_text_and_graphics_use_the_same_font() {
        let mut m = Machine::from_bytes("TEXT.COM", vec![0xcd, 0x20]).unwrap();
        m.mode(3);
        let mut frame = Vec::new();
        let base = m.video.base();
        for ch in 0..=255u8 {
            let at = base + ch as usize * 2;
            m.mem[at] = ch;
            m.mem[at + 1] = 15;
        }
        m.render(&mut frame);
        let bios = (0..256 * 8).map(|i| m.mem[0xf8000 + i]).collect::<Vec<_>>();
        for ch in 0..256 {
            let rows = &bios[ch * 8..ch * 8 + 8];
            assert_eq!(rows.iter().all(|&b| b == 0), matches!(ch, 0 | 32 | 255), "{ch}");
            for (dy, row) in rows.iter().enumerate() {
                let left = (ch / 80 * 8 + dy) * 640 + ch % 80 * 8;
                for x in 0..8 {
                    assert_eq!(frame[left + x] != 0, row & (128 >> x) != 0);
                }
            }
        }
        m.mode(0x13);
        m.character(0, 0, b'F', Some(15));
        m.render(&mut frame);
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(frame[y * 320 + x] != 0, bios[8 * b'F' as usize + y] & (128 >> x) != 0);
            }
        }
    }

    #[test]
    fn line_joins_and_shading() {
        let single = Video::glyph(196);
        let double = Video::glyph(205);
        assert_ne!(single, double);
        for (corner, side, top) in [(218, 179, single), (201, 186, double), (213, 179, double), (214, 186, single)] {
            let rows = Video::glyph(corner);
            assert_eq!(rows[7], Video::glyph(side)[0]);
            for i in 0..8 {
                assert_eq!(rows[i] >> 7, top[i] & 1);
            }
        }
        for (ch, expected) in [(176, 16), (177, 32), (178, 48)] {
            assert_eq!(Video::glyph(ch).iter().map(|b| b.count_ones()).sum::<u32>(), expected);
        }
    }
}
