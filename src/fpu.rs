//! 8087/387 math coprocessor subset for the real-mode interpreter.
//! Values live in host doubles; 32/64/80-bit memory formats are converted
//! on load/store. The exception model is not modelled — guests read the
//! comparison bits and the control word, which are tracked.
use super::cpu::Op::{self, *};
use super::*;

#[derive(Serialize, Deserialize)]
pub(crate) struct Fpu {
    st: [f64; 8],
    top: u8,
    cw: u16,
    sw: u16,
}
impl Default for Fpu {
    fn default() -> Self {
        Self {
            st: [0.; 8],
            top: 0,
            cw: 0x037f,
            sw: 0,
        }
    }
}
impl Fpu {
    pub fn valid(&self) -> bool {
        self.top < 8
    }
    fn push(&mut self, v: f64) {
        self.top = self.top.wrapping_sub(1) & 7;
        self.st[self.top as usize] = v;
    }
    fn pop(&mut self) -> f64 {
        let v = self.st[self.top as usize];
        self.top = (self.top + 1) & 7;
        v
    }
    fn get(&self, i: usize) -> f64 {
        self.st[(self.top as usize + i) & 7]
    }
    fn set(&mut self, i: usize, v: f64) {
        self.st[(self.top as usize + i) & 7] = v
    }
    fn top_bits(&mut self) {
        self.sw = (self.sw & !0x3800) | ((self.top as u16) << 11)
    }
    /// Ordered compare: equal sets C3, below sets C0, unordered all three.
    fn compare(&mut self, a: f64, b: f64) {
        self.sw &= !0x4500;
        if a.is_nan() || b.is_nan() {
            self.sw |= 0x4500;
        } else if a < b {
            self.sw |= 0x0100;
        } else if a == b {
            self.sw |= 0x4000;
        }
    }
    fn round(&self, v: f64) -> f64 {
        match (self.cw >> 10) & 3 {
            0 => v.round_ties_even(),
            1 => v.floor(),
            2 => v.ceil(),
            _ => v.trunc(),
        }
    }
}

fn f80_to_f64(b: &[u8]) -> f64 {
    let m = u64::from_le_bytes(b[..8].try_into().unwrap());
    let se = u16::from_le_bytes([b[8], b[9]]);
    let sign = (se & 0x8000) != 0;
    let exp = (se & 0x7fff) as i32;
    let v = if m == 0 && exp == 0 {
        0.
    } else if exp == 0x7fff || m >> 63 == 0 {
        f64::NAN
    } else {
        (m as f64) * 2f64.powi(exp - 16383 - 63)
    };
    if sign {
        -v
    } else {
        v
    }
}
fn f64_to_f80(v: f64) -> [u8; 10] {
    let bits = v.to_bits();
    let sign = ((bits >> 63) as u16) << 15;
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1 << 52) - 1);
    let mut out = [0u8; 10];
    out[9] = sign as u8;
    if exp == 0 && frac == 0 {
        return out;
    }
    if exp == 0x7ff {
        out[..8].copy_from_slice(&(1u64 << 63).to_le_bytes());
        out[8] = 0xff;
        out[9] = (0x7f | sign) as u8;
        return out;
    }
    let (e, m) = if exp == 0 {
        let shift = frac.leading_zeros() as i32 + 1;
        let m = ((frac << shift) & ((1 << 52) - 1)) | (1 << 52);
        (16383 - 1022 - shift, m)
    } else {
        (exp - 1023 + 16383, frac | (1 << 52))
    };
    out[..8].copy_from_slice(&(m << 11).to_le_bytes());
    out[8] = (e & 0x7f) as u8;
    out[9] = (((e >> 8) & 0x7f) as u16 | sign) as u8;
    out
}

impl Machine {
    fn fbytes(&self, o: Op, n: usize) -> Vec<u8> {
        match o {
            Mem(a) => (0..n).map(|i| self.vread(a + i)).collect(),
            Reg(_) => unreachable!(),
        }
    }
    fn f32(&self, o: Op) -> f64 {
        let b: [u8; 4] = self.fbytes(o, 4).try_into().unwrap();
        f32::from_le_bytes(b) as f64
    }
    fn f64(&self, o: Op) -> f64 {
        let b: [u8; 8] = self.fbytes(o, 8).try_into().unwrap();
        f64::from_le_bytes(b)
    }
    fn fi(&self, o: Op, bytes: usize) -> f64 {
        let b = self.fbytes(o, bytes);
        let mut pad = [0u8; 8];
        pad[..bytes].copy_from_slice(&b);
        if b[bytes - 1] & 0x80 != 0 {
            pad[bytes..].fill(0xff)
        }
        i64::from_le_bytes(pad) as f64
    }
    fn fput(&mut self, o: Op, b: &[u8]) {
        if let Mem(a) = o {
            for (i, v) in b.iter().enumerate() {
                self.vwrite(a + i, *v)
            }
        }
    }
    fn st_f32(&mut self, o: Op, v: f64) {
        self.fput(o, &(v as f32).to_le_bytes())
    }
    fn st_f64(&mut self, o: Op, v: f64) {
        self.fput(o, &v.to_le_bytes())
    }
    fn st_i(&mut self, o: Op, v: f64, bytes: usize) {
        let r = self.fpu.round(v);
        match bytes {
            2 => {
                let v = r.clamp(i16::MIN as f64, i16::MAX as f64) as i16;
                self.fput(o, &v.to_le_bytes())
            }
            4 => {
                let v = r.clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                self.fput(o, &v.to_le_bytes())
            }
            _ => {
                let v = r.clamp(-9.2e18, 9.2e18) as i64;
                self.fput(o, &v.to_le_bytes())
            }
        }
    }
    fn fop(&self, k: usize, a: f64, b: f64) -> f64 {
        match k {
            0 => a + b,
            1 => a * b,
            4 => a - b,
            5 => b - a,
            6 => a / b,
            _ => b / a,
        }
    }
    /// Copy the C3/C2/C0 comparison bits into ZF/CF/PF (FCOMIP/FUCOMIP).
    fn fpu_flags(&mut self) {
        let sw = self.fpu.sw;
        self.flag(ZF, sw & 0x4000 != 0);
        self.flag(CF, sw & 0x0100 != 0);
        self.flag(PF, sw & 0x0400 != 0);
    }
    pub(crate) fn x87(&mut self, op: u8, seg: Option<usize>) -> Res<()> {
        let (k, o, _) = self.decode(seg);
        match o {
            Reg(i) => self.x87_reg(op, k, i),
            m => self.x87_mem(op, k, m),
        }
        self.fpu.top_bits();
        Ok(())
    }
    fn x87_reg(&mut self, op: u8, k: usize, i: usize) {
        let a = self.fpu.get(0);
        let b = self.fpu.get(i);
        match op {
            0xd8 => match k {
                2 | 3 => {
                    self.fpu.compare(a, b);
                    if k == 3 {
                        self.fpu.pop();
                    }
                }
                _ => self.fpu.set(0, self.fop(k, a, b)),
            },
            0xdc => match k {
                2 | 3 => {
                    self.fpu.compare(a, b);
                    if k == 3 {
                        self.fpu.pop();
                    }
                }
                _ => self.fpu.set(i, self.fop(k, a, b)),
            },
            0xde => match (k, i) {
                (3, 1) => {
                    self.fpu.compare(a, b);
                    self.fpu.pop();
                    self.fpu.pop();
                }
                (2 | 3, _) => {
                    self.fpu.compare(a, b);
                    if k == 3 {
                        self.fpu.pop();
                    }
                }
                _ => {
                    self.fpu.set(i, self.fop(k, a, b));
                    self.fpu.pop();
                }
            },
            0xda => match (k, i) {
                (0, _) => {
                    let take = match i {
                        0 => self.flags & CF != 0,
                        1 => self.flags & ZF != 0,
                        2 => self.flags & (CF | ZF) != 0,
                        _ => self.flags & PF != 0,
                    };
                    if take {
                        self.fpu.set(0, b)
                    }
                }
                (1, 1) => {
                    self.fpu.compare(a, b);
                    self.fpu.pop();
                }
                _ => (),
            },
            0xd9 => self.x87_d9(k, i, a, b),
            _ => self.x87_other(op, k, i, a, b),
        }
    }
    fn x87_d9(&mut self, k: usize, i: usize, a: f64, b: f64) {
        match (k, i) {
            (0, _) => self.fpu.push(b),
            (1, _) => {
                self.fpu.set(0, b);
                self.fpu.set(i, a)
            }
            (2, 0) => (),
            (4, 0) => self.fpu.set(0, -a),
            (4, 1) => self.fpu.set(0, a.abs()),
            (4, 4) => self.fpu.compare(a, 0.0),
            (5, 0) => self.fpu.push(1.0),
            (5, 1) => self.fpu.push(std::f64::consts::LOG2_10),
            (5, 2) => self.fpu.push(std::f64::consts::LOG2_E),
            (5, 3) => self.fpu.push(std::f64::consts::PI),
            (5, 4) => self.fpu.push(std::f64::consts::LOG10_2),
            (5, 5) => self.fpu.push(std::f64::consts::LN_2),
            (5, 6) => self.fpu.push(0.0),
            (6, 0) => self.fpu.set(0, 2f64.powf(a) - 1.),
            (6, 1) | (6, 5) => {
                let base = self.fpu.pop();
                let arg = self.fpu.get(0);
                let v = arg * (if i == 5 { base + 1. } else { base }).log2();
                self.fpu.set(0, v)
            }
            (6, 2) => {
                self.fpu.set(0, a.tan());
                self.fpu.push(1.0)
            }
            (6, 3) => {
                let x = self.fpu.pop();
                let y = self.fpu.get(0);
                self.fpu.set(0, y.atan2(x))
            }
            (6, 6) => self.fpu.top = self.fpu.top.wrapping_sub(1) & 7,
            (6, 7) => self.fpu.top = (self.fpu.top + 1) & 7,
            (7, 0) => {
                let y = self.fpu.pop();
                let x = self.fpu.pop();
                let q = (x / y).trunc();
                self.fpu.push(x % y);
                self.fpu.sw &= !0x4501;
                let qi = q as i64;
                if qi & 1 != 0 {
                    self.fpu.sw |= 0x0200
                }
                if qi & 2 != 0 {
                    self.fpu.sw |= 0x0100
                }
                if qi & 4 != 0 {
                    self.fpu.sw |= 0x4000
                }
            }
            (7, 2) => self.fpu.set(0, a.sqrt()),
            (7, 3) => {
                self.fpu.set(0, a.sin());
                self.fpu.push(a.cos())
            }
            (7, 4) => self.fpu.set(0, self.fpu.round(a)),
            (7, 5) => {
                let scale = self.fpu.get(1).trunc() as i32;
                self.fpu.set(0, a * 2f64.powi(scale.clamp(-2000, 2000)))
            }
            (7, 6) => self.fpu.set(0, a.sin()),
            (7, 7) => self.fpu.set(0, a.cos()),
            _ => (),
        }
    }
    fn x87_other(&mut self, op: u8, k: usize, i: usize, a: f64, b: f64) {
        match (op, k) {
            (0xdb, 4) => match i {
                2 => self.fpu.sw &= !0x80ff,
                3 => self.fpu = Default::default(),
                _ => (),
            },
            (0xdb, 5 | 6) | (0xdf, 5 | 6) => {
                self.fpu.compare(a, b);
                self.fpu_flags();
                if k == 6 {
                    self.fpu.pop();
                }
            }
            (0xdd, 2) => self.fpu.set(0, b),
            (0xdd, 3) => {
                let v = self.fpu.pop();
                self.fpu.set(i, v)
            }
            (0xdd, 4) => self.fpu.compare(a, b),
            (0xdd, 5) => {
                self.fpu.compare(a, b);
                self.fpu.pop();
            }
            (0xdf, 4) if i == 0 => self.r[AX] = self.fpu.sw,
            _ => (),
        }
    }
    fn x87_mem(&mut self, op: u8, k: usize, o: Op) {
        match (op, k) {
            (0xd8 | 0xdc | 0xda | 0xde, _) => {
                let a = self.fpu.get(0);
                let b = match op {
                    0xd8 => self.f32(o),
                    0xdc => self.f64(o),
                    0xda => self.fi(o, 4),
                    _ => self.fi(o, 2),
                };
                match k {
                    2 | 3 => {
                        self.fpu.compare(a, b);
                        if k == 3 {
                            self.fpu.pop();
                        }
                    }
                    _ => self.fpu.set(0, self.fop(k, a, b)),
                }
            }
            (0xd9, 0) => {
                let v = self.f32(o);
                self.fpu.push(v)
            }
            (0xd9, 2) => {
                let a = self.fpu.get(0);
                self.st_f32(o, a)
            }
            (0xd9, 3) => {
                let a = self.fpu.pop();
                self.st_f32(o, a)
            }
            (0xd9, 4 | 5) => {
                let b = self.fbytes(o, 2);
                self.fpu.cw = u16::from_le_bytes([b[0], b[1]])
            }
            (0xd9, 6) => {
                let mut e = [0u8; 14];
                e[..2].copy_from_slice(&self.fpu.cw.to_le_bytes());
                e[2..4].copy_from_slice(&self.fpu.sw.to_le_bytes());
                self.fput(o, &e)
            }
            (0xd9, 7) => {
                let cw = self.fpu.cw.to_le_bytes();
                self.fput(o, &cw)
            }
            (0xdb, 0) => {
                let v = self.fi(o, 4);
                self.fpu.push(v)
            }
            (0xdb, 2) => {
                let a = self.fpu.get(0);
                self.st_i(o, a, 4)
            }
            (0xdb, 1 | 3) => {
                let a = self.fpu.pop();
                self.st_i(o, a, 4)
            }
            (0xdb, 5) => {
                let b = self.fbytes(o, 10);
                let v = f80_to_f64(&b);
                self.fpu.push(v)
            }
            (0xdb, 7) => {
                let a = self.fpu.pop();
                let b = f64_to_f80(a);
                self.fput(o, &b)
            }
            (0xdd, 0) => {
                let v = self.f64(o);
                self.fpu.push(v)
            }
            (0xdd, 1) => {
                let a = self.fpu.pop();
                self.st_i(o, a, 8)
            }
            (0xdd, 2) => {
                let a = self.fpu.get(0);
                self.st_f64(o, a)
            }
            (0xdd, 3) => {
                let a = self.fpu.pop();
                self.st_f64(o, a)
            }
            (0xdd, 7) => {
                let sw = self.fpu.sw.to_le_bytes();
                self.fput(o, &sw)
            }
            (0xdf, 0) => {
                let v = self.fi(o, 2);
                self.fpu.push(v)
            }
            (0xdf, 2) => {
                let a = self.fpu.get(0);
                self.st_i(o, a, 2)
            }
            (0xdf, 1 | 3) => {
                let a = self.fpu.pop();
                self.st_i(o, a, 2)
            }
            (0xdf, 5) => {
                let v = self.fi(o, 8);
                self.fpu.push(v)
            }
            (0xdf, 7) => {
                let a = self.fpu.pop();
                self.st_i(o, a, 8)
            }
            _ => (),
        }
    }
}
