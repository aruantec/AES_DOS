use super::*;
#[derive(Clone, Copy)]
pub(crate) enum Op {
    Reg(usize),
    Mem(usize),
}
use Op::*;
impl Machine {
    pub(crate) fn word(&self, a: usize) -> u16 {
        u16::from_le_bytes([self.mem[a & 0xfffff], self.mem[(a + 1) & 0xfffff]])
    }
    pub(crate) fn put(&mut self, a: usize, v: u16) {
        self.mem[a & 0xfffff] = v as u8;
        self.mem[(a + 1) & 0xfffff] = (v >> 8) as u8
    }
    pub(crate) fn fetch(&mut self) -> u8 {
        let a = addr(self.s[CS], self.ip);
        self.ip = self.ip.wrapping_add(1);
        self.mem[a]
    }
    pub(crate) fn imm(&mut self, w: bool) -> u16 {
        let a = self.fetch() as u16;
        if w {
            a | ((self.fetch() as u16) << 8)
        } else {
            a
        }
    }
    pub(crate) fn push(&mut self, v: u16) {
        self.r[SP] = self.r[SP].wrapping_sub(2);
        self.put(addr(self.s[SS], self.r[SP]), v)
    }
    pub(crate) fn pop(&mut self) -> u16 {
        let v = self.word(addr(self.s[SS], self.r[SP]));
        self.r[SP] = self.r[SP].wrapping_add(2);
        v
    }
    pub(crate) fn get8(&self, i: usize) -> u8 {
        (self.r[i & 3] >> ((i & 4) * 2)) as u8
    }
    pub(crate) fn set8(&mut self, i: usize, v: u8) {
        let k = (i & 4) * 2;
        self.r[i & 3] = (self.r[i & 3] & !(255 << k)) | ((v as u16) << k)
    }
    pub(crate) fn seg(&self, s: Option<usize>) -> u16 {
        match s {
            Some(i) => self.sreg(i),
            None => self.s[DS],
        }
    }
    pub(crate) fn sreg(&self, i: usize) -> u16 {
        match i & 7 {
            4 => self.fs,
            5 => self.gs,
            i => self.s[i & 3],
        }
    }
    pub(crate) fn set_seg(&mut self, i: usize, v: u16) {
        match i & 7 {
            4 => self.fs = v,
            5 => self.gs = v,
            i => self.s[i & 3] = v,
        }
    }
    pub(crate) fn read(&self, o: Op, w: bool) -> u16 {
        match o {
            Reg(i) => {
                if w {
                    self.r[i]
                } else {
                    self.get8(i) as u16
                }
            }
            Mem(a) => {
                if w {
                    u16::from_le_bytes([self.vread(a), self.vread(a + 1)])
                } else {
                    self.vread(a) as u16
                }
            }
        }
    }
    pub(crate) fn write(&mut self, o: Op, w: bool, v: u16) {
        match o {
            Reg(i) => {
                if w {
                    self.r[i] = v
                } else {
                    self.set8(i, v as u8)
                }
            }
            Mem(a) => {
                self.vwrite(a, v as u8);
                if w {
                    self.vwrite(a + 1, (v >> 8) as u8)
                }
            }
        }
    }
    pub(crate) fn decode(&mut self, seg: Option<usize>) -> (usize, Op, u16) {
        let m = self.fetch() as usize;
        let g = (m >> 3) & 7;
        let rm = m & 7;
        if m >= 192 {
            return (g, Reg(rm), 0);
        }
        if self.address32 {
            let reg = |m: &Self, r: usize| (m.high[r] as u32) << 16 | m.r[r] as u32;
            let (base, index) = if rm == 4 {
                let sib = self.fetch() as usize;
                let i = (sib >> 3) & 7;
                (sib & 7, if i == SP { 0 } else { reg(self, i) << (sib >> 6) })
            } else { (rm, 0) };
            let direct = m < 64 && base == BP;
            let offset = index.wrapping_add(if direct { 0 } else { reg(self, base) })
                .wrapping_add(match m >> 6 {
                    1 => self.fetch() as i8 as u32,
                    2 => self.fetch32(),
                    _ if direct => self.fetch32(),
                    _ => 0,
                });
            let segment = seg.unwrap_or(if !direct && matches!(base, SP | BP) { SS } else { DS });
            let linear = (self.seg(Some(segment)) as u32 * 16).wrapping_add(offset);
            return (g, Mem(linear as usize & 0xfffff), offset as u16);
        }
        let base = match rm {
            0 => self.r[BX].wrapping_add(self.r[SI]),
            1 => self.r[BX].wrapping_add(self.r[DI]),
            2 => self.r[BP].wrapping_add(self.r[SI]),
            3 => self.r[BP].wrapping_add(self.r[DI]),
            4 => self.r[SI],
            5 => self.r[DI],
            6 if m < 64 => self.imm(true),
            6 => self.r[BP],
            _ => self.r[BX],
        };
        let o = base.wrapping_add(match m >> 6 {
            1 => self.fetch() as i8 as u16,
            2 => self.imm(true),
            _ => 0,
        });
        let s = seg.unwrap_or(if rm == 2 || rm == 3 || rm == 6 && m >= 64 {
            SS
        } else {
            DS
        });
        (g, Mem(addr(self.seg(Some(s)), o)), o)
    }
    pub(crate) fn flag(&mut self, f: u16, on: bool) {
        if on {
            self.flags |= f
        } else {
            self.flags &= !f
        }
    }
    fn szp(&mut self, x: u16, w: bool) {
        self.flag(ZF, x == 0);
        self.flag(SF, x & if w { 32768 } else { 128 } != 0);
        self.flag(PF, (x as u8).count_ones() % 2 == 0)
    }
    pub(crate) fn alu(&mut self, k: usize, a: u16, b: u16, w: bool) -> u16 {
        let c = if k == 2 || k == 3 { self.flags & 1 } else { 0 };
        let mask = if w { 65535 } else { 255 };
        let sign = mask / 2 + 1;
        let v = match k {
            0 | 2 => a.wrapping_add(b).wrapping_add(c),
            1 => a | b,
            4 => a & b,
            6 => a ^ b,
            _ => a.wrapping_sub(b).wrapping_sub(c),
        } & mask;
        let sub = matches!(k, 3 | 5 | 7);
        if matches!(k, 1 | 4 | 6) {
            self.flags &= !(CF | OF | AF)
        } else {
            self.flag(
                CF,
                if sub {
                    (a as u32) < b as u32 + c as u32
                } else {
                    a as u32 + b as u32 + c as u32 > mask as u32
                },
            );
            self.flag(
                OF,
                ((a ^ b) ^ if sub { 0 } else { 65535 }) & (a ^ v) & sign != 0,
            );
            self.flag(AF, (a ^ b ^ v) & 16 != 0)
        }
        self.szp(v, w);
        v
    }
    fn inc(&mut self, o: Op, w: bool, dec: bool) {
        let c = self.flags & 1;
        let v = self.alu(if dec { 5 } else { 0 }, self.read(o, w), 1, w);
        self.flags = (self.flags & !1) | c;
        self.write(o, w, v)
    }
    pub(crate) fn cond(&self, n: u8) -> bool {
        let f = self.flags;
        let lt = (f & SF != 0) ^ (f & OF != 0);
        (match (n >> 1) & 7 {
            0 => f & OF != 0,
            1 => f & CF != 0,
            2 => f & ZF != 0,
            3 => f & (CF | ZF) != 0,
            4 => f & SF != 0,
            5 => f & PF != 0,
            6 => lt,
            _ => lt || f & ZF != 0,
        }) ^ (n & 1 != 0)
    }
    fn shift(&mut self, o: Op, w: bool, k: usize, n: u8) {
        let mut a = self.read(o, w);
        let mask = if w { 65535 } else { 255 };
        let sign = mask / 2 + 1;
        for _ in 0..n & 31 {
            let old = a;
            let right = matches!(k, 1 | 3 | 5 | 7);
            let c = self.flags & 1;
            a = if right {
                (a >> 1)
                    | match k {
                        1 => (a & 1) * sign,
                        3 => c * sign,
                        7 => a & sign,
                        _ => 0,
                    }
            } else {
                ((a << 1) & mask)
                    | match k {
                        0 => a / sign,
                        2 => c,
                        _ => 0,
                    }
            };
            self.flag(CF, old & (if right { 1 } else { sign }) != 0);
            self.flag(OF, (old ^ a) & sign != 0);
            if k >= 4 {
                self.szp(a, w)
            }
        }
        self.write(o, w, a)
    }
    fn muldiv(&mut self, k: usize, v: u16, w: bool) -> Res<()> {
        let signed = k & 1 != 0;
        let bits = if w { 16 } else { 8 };
        let ext = |x: u16| {
            if !signed {
                x as i64
            } else if w {
                x as i16 as i64
            } else {
                x as i8 as i64
            }
        };
        let b = ext(v);
        if k < 6 {
            let p = ext(self.read(Reg(0), w)) * b;
            self.r[AX] = p as u16;
            if w {
                self.r[DX] = (p >> 16) as u16
            }
            self.flag(CF | OF, ext((p & ((1 << bits) - 1)) as u16) != p)
        } else {
            let a = match (w, signed) {
                (true, true) => ((self.r[DX] as i16 as i64) << 16) | self.r[AX] as i64,
                (true, false) => ((self.r[DX] as i64) << 16) | self.r[AX] as i64,
                (false, true) => self.r[AX] as i16 as i64,
                _ => self.r[AX] as i64,
            };
            if b == 0 {
                return Err("Division by zero".into());
            }
            let q = a / b;
            if ext((q & ((1 << bits) - 1)) as u16) != q {
                return Err("Division overflow".into());
            }
            self.write(Reg(0), w, q as u16);
            self.write(Reg(if w { 2 } else { 4 }), w, (a % b) as u16)
        }
        Ok(())
    }
    pub(crate) fn step(&mut self) -> Res<()> {
        // Some drivers PUSHF and far-call a previously saved ROM vector.
        // Dispatch the stub itself, bypassing any new hook at that vector.
        if self.s[CS] == 0xf000 && matches!(self.ip, 0x10 | 0x33) {
            self.service(self.ip as u8)?;
            self.ip = self.pop();
            self.s[CS] = self.pop();
            self.flags = self.pop() | 2;
            return Ok(());
        }
        let start = self.ip;
        let mut seg = None;
        let mut rep = 0;
        self.address32 = false;
        let mut wide = false;
        let mut count = 0;
        let op = loop {
            count += 1;
            if count > 15 {
                return Err("Invalid prefix sequence".into());
            }
            let x = self.fetch();
            match x {
                0x26 | 0x2e | 0x36 | 0x3e => seg = Some(((x >> 3) & 3) as usize),
                0x64 => seg = Some(4),
                0x65 => seg = Some(5),
                0xf2 | 0xf3 => rep = x,
                0xf0 => (),
                0x66 => wide = true,
                0x67 => self.address32 = true,
                _ => break x,
            }
        };
        if wide && !Self::wide_applies(op) {
            wide = false;
        }
        if wide {
            return self.wide(op, seg, rep, start);
        }
        let w = op & 1 != 0;
        let i = (op & 7) as usize;
        let ds = self.seg(seg);
        match op {
            0..=0x3d if i < 6 => {
                let k = (op >> 3) as usize;
                let (dst, b) = if i >= 4 {
                    (Reg(0), self.imm(w))
                } else {
                    let (g, o, _) = self.decode(seg);
                    if i < 2 {
                        (o, self.read(Reg(g), w))
                    } else {
                        (Reg(g), self.read(o, w))
                    }
                };
                let v = self.alu(k, self.read(dst, w), b, w);
                if k != 7 {
                    self.write(dst, w, v)
                }
            }
            6 | 14 | 22 | 30 => self.push(self.s[(op >> 3) as usize]),
            7 | 23 | 31 => self.s[(op >> 3) as usize] = self.pop(),
            0x0f => {
                let n = self.fetch();
                self.ext0f(n, seg)?;
            }
            0x27 | 0x2f | 0x37 | 0x3f => {
                let a = self.get8(0);
                let adj = a & 15 > 9 || self.flags & AF != 0;
                let sub = op & 8 != 0;
                self.flag(AF, adj);
                if op < 0x30 {
                    let hi = a > 0x99 || self.flags & CF != 0;
                    let d = 6 * adj as u8 + 96 * hi as u8;
                    let b = if sub {
                        a.wrapping_sub(d)
                    } else {
                        a.wrapping_add(d)
                    };
                    self.set8(0, b);
                    self.flag(CF, hi);
                    self.szp(b as u16, false)
                } else {
                    if adj {
                        self.r[0] = self.r[0].wrapping_add(if sub { 0xfefa } else { 0x106 })
                    }
                    self.r[0] &= 0xff0f;
                    self.flag(CF, adj)
                }
            }
            0x40..=0x4f => self.inc(Reg(i), true, op >= 0x48),
            0x50..=0x57 => self.push(self.r[i]),
            0x58..=0x5f => self.r[i] = self.pop(),
            0x60 => {
                for v in self.r {
                    self.push(v)
                }
            }
            0x61 => {
                for j in (0..8).rev() {
                    let v = self.pop();
                    if j != SP {
                        self.r[j] = v
                    }
                }
            }
            0x68 | 0x6a => {
                let v = if op == 0x68 {
                    self.imm(true)
                } else {
                    self.fetch() as i8 as u16
                };
                self.push(v)
            }
            0x69 | 0x6b => {
                let (g, o, _) = self.decode(seg);
                let n = if op == 0x69 {
                    self.imm(true) as i16
                } else {
                    self.fetch() as i8 as i16
                };
                let p = self.read(o, true) as i16 as i32 * n as i32;
                self.r[g] = p as u16;
                self.flag(CF | OF, p != p as i16 as i32)
            }
            0x70..=0x7f | 0xe0..=0xe3 | 0xeb => {
                let d = self.fetch() as i8 as u16;
                if (0xe0..=0xe2).contains(&op) {
                    self.r[CX] = self.r[CX].wrapping_sub(1)
                }
                let jump = match op {
                    0xeb => true,
                    0xe3 => self.r[CX] == 0,
                    0xe0..=0xe2 => {
                        self.r[CX] != 0 && (i == 2 || ((self.flags & ZF != 0) == (i == 1)))
                    }
                    _ => self.cond(op),
                };
                if jump {
                    self.ip = self.ip.wrapping_add(d)
                }
            }
            0x80..=0x83 => {
                let (k, o, _) = self.decode(seg);
                let b = if op == 0x83 {
                    self.fetch() as i8 as u16
                } else {
                    self.imm(w)
                };
                let v = self.alu(k, self.read(o, w), b, w);
                if k != 7 {
                    self.write(o, w, v)
                }
            }
            0x84..=0x8f => {
                let (g, o, off) = self.decode(seg);
                match op {
                    0x84 | 0x85 => {
                        self.alu(4, self.read(o, w), self.read(Reg(g), w), w);
                    }
                    0x86 | 0x87 => {
                        let a = self.read(o, w);
                        self.write(o, w, self.read(Reg(g), w));
                        self.write(Reg(g), w, a)
                    }
                    0x88 | 0x89 => self.write(o, w, self.read(Reg(g), w)),
                    0x8a | 0x8b => self.write(Reg(g), w, self.read(o, w)),
                    0x8c => {
                        let v = self.sreg(g);
                        self.write(o, true, v)
                    }
                    0x8d => self.r[g] = off,
                    0x8e => {
                        let v = self.read(o, true);
                        self.set_seg(g, v)
                    }
                    _ => {
                        let v = self.pop();
                        self.write(o, true, v)
                    }
                }
            }
            0x90..=0x97 => self.r.swap(0, i),
            0x98 => self.r[0] = self.r[0] as i8 as u16,
            0x99 => self.r[DX] = (self.r[0] as i16 >> 15) as u16,
            0x9a | 0xea => {
                let ip = self.imm(true);
                let cs = self.imm(true);
                if op == 0x9a {
                    self.push(self.s[CS]);
                    self.push(self.ip)
                }
                self.ip = ip;
                self.s[CS] = cs
            }
            0x9b => (),
            0x9c => self.push(self.flags),
            0x9d => self.flags = self.pop() | 2,
            0x9e => self.flags = (self.flags & 0xff00) | ((self.r[0] >> 8) & 0xd5) | 2,
            0x9f => self.set8(4, self.flags as u8),
            0xa0..=0xa3 => {
                let o = if self.address32 {
                    Mem(((ds as u32 * 16).wrapping_add(self.fetch32())) as usize & 0xfffff)
                } else {
                    Mem(addr(ds, self.imm(true)))
                };
                if i < 2 {
                    self.write(Reg(0), w, self.read(o, w))
                } else {
                    self.write(o, w, self.read(Reg(0), w))
                }
            }
            0xa8 | 0xa9 => {
                let b = self.imm(w);
                self.alu(4, self.read(Reg(0), w), b, w);
            }
            0xa4..=0xaf | 0x6c..=0x6f => {
                if rep != 0 && self.r[CX] == 0 {
                    return Ok(());
                }
                let a = Mem(addr(ds, self.r[SI]));
                let b = Mem(addr(self.s[ES], self.r[DI]));
                let d = if w { 2u16 } else { 1 };
                let d = if self.flags & DF != 0 {
                    d.wrapping_neg()
                } else {
                    d
                };
                match op & 0xfe {
                    0xa4 => self.write(b, w, self.read(a, w)),
                    0xa6 => {
                        self.alu(7, self.read(a, w), self.read(b, w), w);
                    }
                    0xaa => self.write(b, w, self.read(Reg(0), w)),
                    0xac => self.write(Reg(0), w, self.read(a, w)),
                    0xae => {
                        self.alu(7, self.read(Reg(0), w), self.read(b, w), w);
                    }
                    0x6e => self.out(self.r[DX], self.read(a, w), w),
                    _ => {
                        let v = self.input(self.r[DX]);
                        self.write(b, w, v)
                    }
                }
                if matches!(op, 0xa4..=0xa7 | 0xac | 0xad | 0x6e | 0x6f) {
                    self.r[SI] = self.r[SI].wrapping_add(d)
                }
                if !matches!(op, 0xac | 0xad | 0x6e | 0x6f) {
                    self.r[DI] = self.r[DI].wrapping_add(d)
                }
                if rep != 0 {
                    self.r[CX] -= 1;
                    if self.r[CX] != 0
                        && (!matches!(op, 0xa6 | 0xa7 | 0xae | 0xaf)
                            || (rep == 0xf3) == (self.flags & ZF != 0))
                    {
                        self.ip = start
                    }
                }
            }
            0xb0..=0xbf => {
                let v = self.imm(op >= 0xb8);
                self.write(Reg(i), op >= 0xb8, v)
            }
            0xc0 | 0xc1 | 0xd0..=0xd3 => {
                let (k, o, _) = self.decode(seg);
                let n = if op < 0xd0 {
                    self.fetch()
                } else if i >= 2 {
                    self.get8(1)
                } else {
                    1
                };
                self.shift(o, w, k, n)
            }
            0xc2 | 0xc3 | 0xca | 0xcb | 0xcf => {
                let d = if w { 0 } else { self.imm(true) };
                self.ip = self.pop();
                if op >= 0xca {
                    self.s[CS] = self.pop()
                }
                if op == 0xcf {
                    self.flags = self.pop() | 2
                }
                self.r[SP] = self.r[SP].wrapping_add(d)
            }
            0xc4 | 0xc5 => {
                let (g, o, _) = self.decode(seg);
                if let Mem(a) = o {
                    self.r[g] = self.word(a);
                    self.set_seg(if w { DS } else { ES }, self.word(a + 2))
                }
            }
            0xc6 | 0xc7 => {
                let (_, o, _) = self.decode(seg);
                let v = self.imm(w);
                self.write(o, w, v)
            }
            0xc8 => {
                let n = self.imm(true);
                let level = self.fetch() & 31;
                self.push(self.r[BP]);
                let frame = self.r[SP];
                for _ in 1..level {
                    self.r[BP] = self.r[BP].wrapping_sub(2);
                    self.push(self.word(addr(self.s[SS], self.r[BP])))
                }
                if level != 0 {
                    self.push(frame)
                }
                self.r[BP] = frame;
                self.r[SP] = frame.wrapping_sub(n)
            }
            0xc9 => {
                self.r[SP] = self.r[BP];
                self.r[BP] = self.pop()
            }
            0xcc | 0xcd | 0xce => {
                let n = if op == 0xcd {
                    self.fetch()
                } else if op == 0xcc {
                    3
                } else {
                    4
                };
                if op != 0xce || self.flags & OF != 0 {
                    self.int(n)?;
                    if self.waiting {
                        self.ip = start
                    }
                }
            }
            0xd4 | 0xd5 => {
                let d = self.fetch() as u16;
                if d == 0 {
                    return Err("Invalid AAM divisor".into());
                }
                let a = self.get8(0) as u16;
                self.r[0] = if w {
                    (a + self.get8(4) as u16 * d) & 255
                } else {
                    (a / d) << 8 | a % d
                };
                self.szp(self.r[0] & 255, false)
            }
            0xd6 => self.set8(0, if self.flags & CF != 0 { 255 } else { 0 }),
            0xd7 => self.set8(
                0,
                self.mem[addr(ds, self.r[BX].wrapping_add(self.r[0] & 255))],
            ),
            // Math coprocessor (8087/387 subset).
            0xd8..=0xdf => self.x87(op, seg)?,
            // BOUND: raises INT 5 when the index falls outside the pair.
            0x62 => {
                let (g, o, _) = self.decode(seg);
                if let Mem(a) = o {
                    let idx = self.r[g] as i16 as i32;
                    let lo = self.word(a) as i16 as i32;
                    let hi = self.word(a + 2) as i16 as i32;
                    if idx < lo || idx > hi {
                        self.invoke(5);
                    }
                }
            }
            // ARPL is a protected-mode instruction; real-mode code that
            // probes with it only needs its length consumed.
            0x63 => {
                self.decode(seg);
            }
            // ICEBP / INT1: some games and packers execute it as a NOP.
            0xf1 => (),
            0xe4..=0xe7 | 0xec..=0xef => {
                let port = if op >= 0xec {
                    self.r[DX]
                } else {
                    self.fetch() as u16
                };
                if op & 2 != 0 {
                    self.out(port, self.r[0], w)
                } else {
                    let v = self.input(port);
                    self.write(Reg(0), w, v)
                }
            }
            0xe8 | 0xe9 => {
                let d = self.imm(true);
                if !w {
                    self.push(self.ip)
                }
                self.ip = self.ip.wrapping_add(d)
            }
            0xf4 => self.waiting = true,
            0xf5 => self.flags ^= 1,
            0xf6 | 0xf7 => {
                let (k, o, _) = self.decode(seg);
                let a = self.read(o, w);
                match k {
                    0 | 1 => {
                        let b = self.imm(w);
                        self.alu(4, a, b, w);
                    }
                    2 => self.write(o, w, !a),
                    3 => {
                        let v = self.alu(5, 0, a, w);
                        self.write(o, w, v)
                    }
                    _ => self.muldiv(k, a, w)?,
                }
            }
            0xf8..=0xfd => self.flag([CF, IF, DF][i / 2], w),
            0xfe | 0xff => {
                let (k, o, _) = self.decode(seg);
                let v = self.read(o, w);
                match k {
                    0 | 1 => self.inc(o, w, k == 1),
                    2 | 4 => {
                        if k == 2 {
                            self.push(self.ip)
                        }
                        self.ip = v
                    }
                    3 | 5 => {
                        if let Mem(a) = o {
                            let cs = self.word(a + 2);
                            if k == 3 {
                                self.push(self.s[CS]);
                                self.push(self.ip)
                            }
                            self.ip = v;
                            self.s[CS] = cs
                        }
                    }
                    6 => self.push(v),
                    _ => return Err("Invalid FF operation".into()),
                }
            }
            _ => {
                return Err(format!(
                    "Unsupported opcode {op:02X} at {:04X}:{start:04X}",
                    self.s[CS]
                ));
            }
        }
        Ok(())
    }
    fn ext0f(&mut self, n: u8, seg: Option<usize>) -> Res<()> {
        match n {
            0x00 => {
                // Group 6 (286+): the real-mode LDT is empty, TR holds a
                // dummy selector and VERR/VERW accept any selector.
                let (k, o, _) = self.decode(seg);
                match k {
                    0 | 1 => {
                        self.write(o, false, 0);
                    }
                    2 | 3 => (),
                    _ => self.flag(ZF, true),
                }
            }
            0x01 => {
                // SGDT/SIDT report a flat descriptor; LGDT/LIDT/LMSW/INVLPG
                // are recognised and ignored in real mode.
                let (k, o, _) = self.decode(seg);
                if let Mem(a) = o {
                    if k < 2 {
                        for j in 0..6 {
                            self.vwrite(a + j, if j < 2 { 0xff } else { 0 })
                        }
                    }
                } else if k == 4 {
                    // SMSW: PE=0, MP=1, EM=0, ET=1 (387 present).
                    self.write(o, true, 0x12);
                }
            }
            0x20 => {
                // MOV r32, CRn: real mode control registers read zero.
                let m = self.fetch() as usize;
                let rm = m & 7;
                self.r[rm] = 0;
                self.high[rm] = 0;
            }
            0x22 => {
                self.fetch();
            }
            0xa0 => self.push(self.fs),
            0xa1 => self.fs = self.pop(),
            0xa8 => self.push(self.gs),
            0xa9 => self.gs = self.pop(),
            0xa3 | 0xab | 0xb3 | 0xbb => {
                let (g, o, _) = self.decode(seg);
                let bit = self.r[g] as i32;
                let dst = match o {
                    Mem(a) => Mem(a.wrapping_add_signed(((bit >> 4) * 2) as isize) & 0xfffff),
                    _ => o,
                };
                let mask = 1u16 << (bit & 15);
                let value = self.read(dst, true);
                self.flag(CF, value & mask != 0);
                match n {
                    0xab => self.write(dst, true, value | mask),
                    0xb3 => self.write(dst, true, value & !mask),
                    0xbb => self.write(dst, true, value ^ mask),
                    _ => (),
                }
            }
            _ => self.ext0f_tail(n, seg)?,
        }
        Ok(())
    }
    fn ext0f_tail(&mut self, n: u8, seg: Option<usize>) -> Res<()> {
        match n {
            0xba => {
                let (k, o, _) = self.decode(seg);
                let imm = self.fetch();
                let dst = match o {
                    Mem(a) => {
                        Mem(a.wrapping_add_signed(((imm >> 4) as i32 * 2) as isize) & 0xfffff)
                    }
                    _ => o,
                };
                let mask = 1u16 << (imm & 15);
                let value = self.read(dst, true);
                self.flag(CF, value & mask != 0);
                match k {
                    5 => self.write(dst, true, value | mask),
                    6 => self.write(dst, true, value & !mask),
                    7 => self.write(dst, true, value ^ mask),
                    _ => (),
                }
            }
            0xb0 | 0xb1 => {
                let (g, o, _) = self.decode(seg);
                let w = n == 0xb1;
                let dst = self.read(o, w);
                let acc = if w { self.r[AX] } else { self.get8(0) as u16 };
                self.alu(7, dst, acc, w);
                if self.flags & ZF != 0 {
                    let v = self.read(Reg(g), w);
                    self.write(o, w, v)
                } else if w {
                    self.r[AX] = dst
                } else {
                    self.set8(0, dst as u8)
                }
            }
            0xb2 | 0xb4 | 0xb5 => {
                let (g, o, _) = self.decode(seg);
                if let Mem(a) = o {
                    self.r[g] = self.word(a);
                    let s = self.word(a + 2);
                    match n {
                        0xb2 => self.s[SS] = s,
                        0xb4 => self.fs = s,
                        _ => self.gs = s,
                    }
                }
            }
            0xb6 | 0xb7 | 0xbe | 0xbf => {
                let (g, o, _) = self.decode(seg);
                let v = self.read(o, n & 1 != 0);
                self.r[g] = if n == 0xbe { v as i8 as u16 } else { v };
            }
            0xbc | 0xbd => {
                let (g, o, _) = self.decode(seg);
                let v = self.read(o, true);
                self.flag(ZF, v == 0);
                if v != 0 {
                    self.r[g] = if n == 0xbc {
                        v.trailing_zeros() as u16
                    } else {
                        15 - v.leading_zeros() as u16
                    };
                }
            }
            0x40..=0x4f => {
                // CMOVcc (P6): move when the condition holds.
                let (g, o, _) = self.decode(seg);
                if self.cond(n) {
                    let v = self.read(o, true);
                    self.write(Reg(g), true, v);
                }
            }
            0xc0 | 0xc1 => {
                let (g, o, _) = self.decode(seg);
                let w = n == 0xc1;
                let a = self.read(o, w);
                let b = self.read(Reg(g), w);
                let sum = self.alu(0, a, b, w);
                self.write(o, w, sum);
                self.write(Reg(g), w, a);
            }
            0xc8..=0xcf => {
                let g = (n & 7) as usize;
                let v = self.r[g] as u32 | ((self.high[g] as u32) << 16);
                let v = v.swap_bytes();
                self.r[g] = v as u16;
                self.high[g] = (v >> 16) as u16;
            }
            0xa4 | 0xa5 | 0xac | 0xad => self.double_shift(n, seg, false),
            0x80..=0x8f => {
                let d = self.imm(true);
                if self.cond(n) {
                    self.ip = self.ip.wrapping_add(d)
                }
            }
            0x90..=0x9f => {
                let (_, o, _) = self.decode(seg);
                self.write(o, false, self.cond(n) as u16)
            }
            0xaf => {
                let (g, o, _) = self.decode(seg);
                let v = self.r[g] as i16 as i32 * self.read(o, true) as i16 as i32;
                self.r[g] = v as u16;
                self.flag(CF | OF, v != v as i16 as i32)
            }
            _ => return Err(format!("Unsupported 0F {n:02x}")),
        }
        Ok(())
    }
}
