//! 386 operand-size override with 16-bit real-mode addressing.
use super::cpu::{Op, Op::*};
use super::*;
impl Machine {
    /// True when a 66 prefix changes the instruction's operand size.
    /// Byte-sized forms and fixed-size opcodes ignore the prefix, so they
    /// fall back to the normal decode instead of erroring.
    pub(crate) fn wide_applies(op: u8) -> bool {
        matches!(
            op,
            0x0f | 0x40..=0x4f | 0x50..=0x5f | 0x60 | 0x61 | 0x68 | 0x69 | 0x6a | 0x6b
                | 0x81 | 0x83 | 0x85 | 0x87 | 0x89 | 0x8b..=0x8f | 0x90..=0x99
                | 0x9c | 0x9d | 0xa1 | 0xa3 | 0xa5 | 0xa9 | 0xab | 0xad | 0xb8..=0xbf | 0xc1
                | 0xc7 | 0xd1 | 0xd3 | 0xf7 | 0xff
        ) || (op < 0x3e && op & 1 == 1)
    }
    fn dword(&self, o: Op) -> u32 {
        match o {
            Reg(i) => self.r[i] as u32 | ((self.high[i] as u32) << 16),
            Mem(a) => u32::from_le_bytes(std::array::from_fn(|i| self.vread(a + i))),
        }
    }
    fn store32(&mut self, o: Op, v: u32) {
        match o {
            Reg(i) => {
                self.r[i] = v as u16;
                self.high[i] = (v >> 16) as u16
            }
            Mem(a) => {
                for (i, b) in v.to_le_bytes().iter().enumerate() {
                    self.vwrite(a + i, *b)
                }
            }
        }
    }
    pub(crate) fn fetch32(&mut self) -> u32 {
        self.imm(true) as u32 | ((self.imm(true) as u32) << 16)
    }
    fn alu32(&mut self, k: usize, d: Op, b: u32) {
        let a = self.dword(d);
        let carry = if k == 2 || k == 3 {
            (self.flags & 1) as u32
        } else {
            0
        };
        let v = match k {
            0 | 2 => a.wrapping_add(b).wrapping_add(carry),
            1 => a | b,
            4 => a & b,
            6 => a ^ b,
            _ => a.wrapping_sub(b).wrapping_sub(carry),
        };
        if matches!(k, 1 | 4 | 6) {
            self.flags &= !(CF | OF | AF)
        } else {
            let sub = matches!(k, 3 | 5 | 7);
            self.flag(
                CF,
                if sub {
                    (a as u64) < b as u64 + carry as u64
                } else {
                    a as u64 + b as u64 + carry as u64 > u32::MAX as u64
                },
            );
            self.flag(
                OF,
                ((a ^ b) ^ if sub { 0 } else { u32::MAX }) & (a ^ v) & 0x80000000 != 0,
            );
            self.flag(AF, (a ^ b ^ v) & 16 != 0)
        }
        self.flag(SF, v >> 31 != 0);
        self.flag(ZF, v == 0);
        self.flag(PF, (v as u8).count_ones() % 2 == 0);
        if k != 7 {
            self.store32(d, v)
        }
    }
    pub(crate) fn double_shift(&mut self, op: u8, seg: Option<usize>, wide: bool) {
        let (g, o, _) = self.decode(seg);
        let count = if op & 1 == 0 { self.fetch() } else { self.get8(CX) } & 31;
        if count == 0 { return; }
        let bits = if wide { 32 } else { 16 };
        let mask = (1u64 << bits) - 1;
        let sign = 1u64 << (bits - 1);
        let dst = self.dword(o) as u64 & mask;
        let src = self.dword(Reg(g)) as u64 & mask;
        let (result, carry) = if op & 8 == 0 {
            let pair = dst << bits | src;
            ((pair << count) >> bits, (pair >> (2 * bits - count)) & 1)
        } else {
            let pair = src << bits | dst;
            ((pair >> count) & mask, (pair >> (count - 1)) & 1)
        };
        let result = result & mask;
        self.flag(CF, carry != 0);
        if count == 1 { self.flag(OF, (result ^ dst) & sign != 0); }
        self.flag(SF, result & sign != 0);
        self.flag(ZF, result == 0);
        self.flag(PF, (result as u8).count_ones() % 2 == 0);
        if wide { self.store32(o, result as u32); }
        else { self.write(o, true, result as u16); }
    }

    fn shift32(&mut self, k: usize, o: Op, count: u8) {
        let n = count & 31;
        if n == 0 { return; }
        let a = self.dword(o);
        let mut v = a;
        let mut carry = (self.flags & CF) as u32;
        for _ in 0..n {
            let old = v;
            v = match k {
                0 => old.rotate_left(1),
                1 => old.rotate_right(1),
                2 => old << 1 | carry,
                3 => old >> 1 | carry << 31,
                4 | 6 => old << 1,
                5 => old >> 1,
                _ => (old as i32 >> 1) as u32,
            };
            carry = if k & 1 == 0 { old >> 31 } else { old & 1 };
        }
        self.flag(CF, carry != 0);
        if n == 1 {
            let overflow = match k {
                1 | 3 => (v >> 31) ^ ((v >> 30) & 1),
                5 => a >> 31,
                7 => 0,
                _ => (v >> 31) ^ carry,
            };
            self.flag(OF, overflow != 0);
        }
        if k >= 4 {
            self.flag(SF, v >> 31 != 0);
            self.flag(ZF, v == 0);
            self.flag(PF, (v as u8).count_ones() % 2 == 0);
        }
        self.store32(o, v);
    }

    fn imul32(&mut self, g: usize, a: u32, b: u32) {
        let product = a as i32 as i64 * b as i32 as i64;
        self.store32(Reg(g), product as u32);
        self.flag(CF | OF, product != product as i32 as i64);
    }

    pub(crate) fn wide(&mut self, op: u8, seg: Option<usize>, rep: u8, start: u16) -> Res<()> {
        let reg = Reg((op & 7) as usize);
        let ds = self.seg(seg);
        match op {
            0..=0x3d if matches!(op & 7, 1 | 3 | 5) => {
                let k = (op >> 3) as usize;
                let (d, b) = if op & 7 == 5 {
                    (Reg(0), self.fetch32())
                } else {
                    let (g, o, _) = self.decode(seg);
                    if op & 7 == 1 {
                        (o, self.dword(Reg(g)))
                    } else {
                        (Reg(g), self.dword(o))
                    }
                };
                self.alu32(k, d, b)
            }
            0x0f => {
                let ext = self.fetch();
                match ext {
                    0xc8..=0xcf => {
                        let reg = Reg((ext & 7) as usize);
                        self.store32(reg, self.dword(reg).swap_bytes());
                    }
                    0xb6 | 0xb7 | 0xbe | 0xbf => {
                        let (g, o, _) = self.decode(seg);
                        let v = self.read(o, ext & 1 != 0);
                        self.store32(Reg(g), match ext {
                            0xbe => v as i8 as u32,
                            0xbf => v as i16 as u32,
                            _ => v as u32,
                        });
                    }
                    0xa4 | 0xa5 | 0xac | 0xad => self.double_shift(ext, seg, true),
                    0xa3 | 0xab | 0xb3 | 0xbb => {
                        let (g, o, _) = self.decode(seg);
                        let bit = self.dword(Reg(g)) as i32;
                        let dst = match o {
                            Mem(a) => Mem(a.wrapping_add_signed(((bit >> 5) * 4) as isize) & 0xfffff),
                            _ => o,
                        };
                        let mask = 1u32 << (bit & 31);
                        let value = self.dword(dst);
                        self.flag(CF, value & mask != 0);
                        match ext {
                            0xab => self.store32(dst, value | mask),
                            0xb3 => self.store32(dst, value & !mask),
                            0xbb => self.store32(dst, value ^ mask),
                            _ => (),
                        }
                    }
                    0xaf => {
                        let (g, o, _) = self.decode(seg);
                        self.imul32(g, self.dword(Reg(g)), self.dword(o));
                    }
                    0x00 => {
                        let (k, o, _) = self.decode(seg);
                        match k {
                            0 | 1 => self.store32(o, 0),
                            2 | 3 => (),
                            _ => self.flag(ZF, true),
                        }
                    }
                    0x40..=0x4f => {
                        let (g, o, _) = self.decode(seg);
                        if self.cond(ext) {
                            let v = self.dword(o);
                            self.store32(Reg(g), v);
                        }
                    }
                    0x90..=0x9f => {
                        // SETcc into a byte regardless of operand size.
                        let (_, o, _) = self.decode(seg);
                        self.write(o, false, self.cond(ext) as u16)
                    }
                    0x01 => {
                        let (k, o, _) = self.decode(seg);
                        if let Mem(a) = o {
                            if k < 2 {
                                for j in 0..10 {
                                    self.vwrite(a + j, if j < 2 { 0xff } else { 0 })
                                }
                            }
                        } else if k == 4 {
                            self.store32(o, 0x12);
                        }
                    }
                    0xb0 | 0xb1 => {
                        let (g, o, _) = self.decode(seg);
                        if ext == 0xb0 {
                            let dst = self.read(o, false);
                            self.alu(7, dst, self.get8(0) as u16, false);
                            if self.flags & ZF != 0 {
                                let v = self.read(Reg(g), false);
                                self.write(o, false, v)
                            } else {
                                self.set8(0, dst as u8)
                            }
                        } else {
                            let dst = self.dword(o);
                            let acc = self.dword(Reg(AX));
                            self.alu32(7, o, acc);
                            if self.flags & ZF != 0 {
                                let v = self.dword(Reg(g));
                                self.store32(o, v)
                            } else {
                                self.store32(Reg(AX), dst)
                            }
                        }
                    }
                    0xb2 | 0xb4 | 0xb5 => {
                        let (g, o, _) = self.decode(seg);
                        if let Mem(a) = o {
                            let sreg = self.word(a + 2);
                            self.store32(Reg(g), self.word(a) as u32);
                            match ext {
                                0xb2 => self.s[SS] = sreg,
                                0xb4 => self.fs = sreg,
                                _ => self.gs = sreg,
                            }
                        }
                    }
                    0xba => {
                        let (k, o, _) = self.decode(seg);
                        let imm = self.fetch();
                        let dst = match o {
                            Mem(a) => {
                                Mem(a.wrapping_add_signed(((imm >> 5) * 4) as isize) & 0xfffff)
                            }
                            _ => o,
                        };
                        let mask = 1u32 << (imm & 31);
                        let value = self.dword(dst);
                        self.flag(CF, value & mask != 0);
                        match k {
                            5 => self.store32(dst, value | mask),
                            6 => self.store32(dst, value & !mask),
                            7 => self.store32(dst, value ^ mask),
                            _ => (),
                        }
                    }
                    0xbc | 0xbd => {
                        let (g, o, _) = self.decode(seg);
                        let v = self.dword(o);
                        self.flag(ZF, v == 0);
                        if v != 0 {
                            let bits = if ext == 0xbc {
                                v.trailing_zeros()
                            } else {
                                31 - v.leading_zeros()
                            };
                            self.store32(Reg(g), bits);
                        }
                    }
                    0xc1 => {
                        let (g, o, _) = self.decode(seg);
                        let a = self.dword(o);
                        let b = self.dword(Reg(g));
                        self.alu32(0, o, b);
                        self.store32(Reg(g), a);
                    }
                    0x80..=0x8f => {
                        let displacement = self.fetch32();
                        if self.cond(ext) {
                            self.ip = self.ip.wrapping_add(displacement as u16);
                        }
                    }
                    _ => return Err(format!("Unsupported 386 opcode 66 0f {ext:02x}")),
                }
            }
            0x60 => {
                let sp = self.dword(Reg(SP));
                for j in 0..8 {
                    let v = if j == 4 { sp } else { self.dword(Reg(j)) };
                    self.push((v >> 16) as u16);
                    self.push(v as u16);
                }
            }
            0x61 => {
                for j in (0..8).rev() {
                    let v = self.pop() as u32 | ((self.pop() as u32) << 16);
                    if j != 4 {
                        self.store32(Reg(j), v)
                    }
                }
            }
            0x8c => {
                let (g, o, _) = self.decode(seg);
                let v = self.sreg(g) as u32;
                self.store32(o, v);
            }
            0x8d => {
                let (g, _, off) = self.decode(seg);
                self.store32(Reg(g), off as u32);
            }
            0x8e => {
                let (g, o, _) = self.decode(seg);
                let v = self.read(o, true);
                self.set_seg(g, v);
            }
            0x8f => {
                let (k, o, _) = self.decode(seg);
                if k == 0 {
                    let v = self.pop() as u32 | ((self.pop() as u32) << 16);
                    self.store32(o, v);
                } else {
                    return Err(format!("Unsupported 386 opcode 66 8f /{k}"));
                }
            }
            0x90..=0x97 => {
                let g = (op & 7) as usize;
                let a = self.dword(Reg(0));
                let b = self.dword(Reg(g));
                self.store32(Reg(0), b);
                self.store32(Reg(g), a);
            }
            0xa9 => {
                let imm = self.fetch32();
                self.alu32(4, Reg(0), imm);
            }
            0x69 | 0x6b => {
                let (g, o, _) = self.decode(seg);
                let b = if op == 0x69 { self.fetch32() } else { self.fetch() as i8 as u32 };
                self.imul32(g, self.dword(o), b);
            }
            0xc1 | 0xd1 | 0xd3 => {
                let (k, o, _) = self.decode(seg);
                let count = match op { 0xc1 => self.fetch(), 0xd1 => 1, _ => self.get8(CX) };
                self.shift32(k, o, count);
            }
            0xf7 => {
                let (k, o, _) = self.decode(seg);
                let b = self.dword(o);
                let a = self.dword(Reg(AX));
                match k {
                    0 => {
                        let value = b & self.fetch32();
                        self.flags &= !(CF | OF);
                        self.flag(SF, value >> 31 != 0);
                        self.flag(ZF, value == 0);
                        self.flag(PF, (value as u8).count_ones() % 2 == 0);
                    }
                    2 => self.store32(o, !b),
                    3 => {
                        self.store32(o, 0);
                        self.alu32(5, o, b);
                    }
                    4 | 5 => {
                        let product = if k == 4 { a as u64 * b as u64 }
                            else { (a as i32 as i64 * b as i32 as i64) as u64 };
                        self.store32(Reg(AX), product as u32);
                        self.store32(Reg(DX), (product >> 32) as u32);
                        self.flag(CF | OF, if k == 4 { product > u32::MAX as u64 }
                            else { product != product as i32 as u64 });
                    }
                    6 | 7 => {
                        if b == 0 { return Err("Division by zero".into()); }
                        let pair = (self.dword(Reg(DX)) as u64) << 32 | a as u64;
                        let (q, r) = if k == 6 {
                            let q = u32::try_from(pair / b as u64).map_err(|_| "Division overflow")?;
                            (q, (pair % b as u64) as u32)
                        } else {
                            let a = pair as i64;
                            let b = b as i32 as i64;
                            let q = a.checked_div(b).and_then(|v| i32::try_from(v).ok())
                                .ok_or("Division overflow")?;
                            (q as u32, (a % b) as u32)
                        };
                        self.store32(Reg(AX), q);
                        self.store32(Reg(DX), r);
                    }
                    _ => return Err("Invalid 386 F7 operation".into()),
                }
            }
            0xff => {
                let (k, o, _) = self.decode(seg);
                match k {
                    0 | 1 => {
                        let carry = self.flags & CF;
                        self.alu32(if k == 0 { 0 } else { 5 }, o, 1);
                        self.flag(CF, carry != 0);
                    }
                    6 => {
                        let v = self.dword(o);
                        self.push((v >> 16) as u16);
                        self.push(v as u16);
                    }
                    _ => return Err(format!("Unsupported 386 opcode 66 ff /{k}")),
                }
            }
            0x98 => self.store32(Reg(AX), self.r[AX] as i16 as u32),
            0x40..=0x4f => {
                let old = self.flags & CF;
                self.alu32(if op < 0x48 { 0 } else { 5 }, reg, 1);
                self.flag(CF, old != 0)
            }
            0x50..=0x57 | 0x68 | 0x6a => {
                let v = match op {
                    0x68 => self.fetch32(),
                    0x6a => self.fetch() as i8 as u32,
                    _ => self.dword(reg),
                };
                self.push((v >> 16) as u16);
                self.push(v as u16)
            }
            0x58..=0x5f => {
                let v = self.pop() as u32 | ((self.pop() as u32) << 16);
                self.store32(reg, v)
            }
            0x81 | 0x83 => {
                let (k, o, _) = self.decode(seg);
                let b = if op == 0x81 {
                    self.fetch32()
                } else {
                    self.fetch() as i8 as u32
                };
                self.alu32(k, o, b)
            }
            0x85 => {
                let (g, o, _) = self.decode(seg);
                let a = self.dword(o);
                self.alu32(4, o, self.dword(Reg(g)));
                self.store32(o, a)
            }
            0x87 => {
                let (g, o, _) = self.decode(seg);
                let v = self.dword(o);
                self.store32(o, self.dword(Reg(g)));
                self.store32(Reg(g), v);
            }
            0x89 | 0x8b => {
                let (g, o, _) = self.decode(seg);
                if op == 0x89 {
                    self.store32(o, self.dword(Reg(g)))
                } else {
                    self.store32(Reg(g), self.dword(o))
                }
            }
            0x99 => self.store32(Reg(DX), (self.dword(Reg(AX)) as i32 >> 31) as u32),
            0x9c => {
                self.push(0);
                self.push(self.flags)
            }
            0x9d => {
                self.flags = self.pop() | 2;
                self.pop();
            }
            0xa1 | 0xa3 => {
                let a = Mem(addr(ds, self.imm(true)));
                if op == 0xa1 {
                    self.store32(Reg(AX), self.dword(a))
                } else {
                    self.store32(a, self.dword(Reg(AX)))
                }
            }
            0xa5 | 0xab | 0xad => {
                if rep != 0 && self.r[CX] == 0 {
                    return Ok(());
                }
                let d = if self.flags & DF == 0 { 4 } else { 0xfffc };
                let v = if op == 0xab {
                    self.dword(Reg(AX))
                } else {
                    let a = addr(ds, self.r[SI]);
                    self.r[SI] = self.r[SI].wrapping_add(d);
                    self.dword(Mem(a))
                };
                if op == 0xad {
                    self.store32(Reg(AX), v)
                } else {
                    self.store32(Mem(addr(self.s[ES], self.r[DI])), v);
                    self.r[DI] = self.r[DI].wrapping_add(d)
                }
                if rep != 0 {
                    self.r[CX] -= 1;
                    if self.r[CX] != 0 {
                        self.ip = start
                    }
                }
            }
            0xb8..=0xbf => {
                let v = self.fetch32();
                self.store32(reg, v)
            }
            0xc7 => {
                let (_, o, _) = self.decode(seg);
                let v = self.fetch32();
                self.store32(o, v)
            }
            _ => return Err(format!("Unsupported 386 opcode 66 {op:02x}")),
        }
        Ok(())
    }
}
