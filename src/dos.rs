use super::*;
impl Machine {
    pub(crate) fn invoke(&mut self, n: u8) {
        let a = n as usize * 4;
        self.push(self.flags);
        self.push(self.s[CS]);
        self.push(self.ip);
        self.flags &= !0x300;
        self.s[CS] = self.word(a + 2);
        self.ip = self.word(a);
    }
    fn key_read(&mut self, peek: bool) -> u16 {
        let v = if peek {
            self.keys.front().copied()
        } else {
            self.keys.pop_front()
        };
        if peek {
            self.flag(ZF, v.is_none())
        } else if v.is_none() {
            self.waiting = true
        }
        v.unwrap_or(0)
    }
    pub(crate) fn int(&mut self, n: u8) -> Res<()> {
        let vector = n as usize * 4;
        if self.word(vector + 2)==0xf100 && self.word(vector)==0x67 {
            return self.service(0x67);
        }
        if self.word(vector + 2) != 0xf000 {
            self.invoke(n);
            return Ok(());
        }
        // Guest handlers can save the original BIOS vector under another INT.
        // Dispatch by the target stub, just like a call through the old vector.
        let n = u8::try_from(self.word(vector)).map_err(|_| format!("Unknown ROM vector {n:02X}"))?;
        self.service(n)
    }
    pub(crate) fn service(&mut self, n: u8) -> Res<()> {
        let ah = self.get8(4);
        match n {
            0x09 => self.ports[0x60] = 0,
            0x08 => {
                if self.word(0x1c * 4 + 2) != 0xf000 { self.invoke(0x1c); }
            }
            0x10 => self.bios_video(),
            0x11 => self.r[AX] = self.word(0x410),
            0x12 => self.r[AX] = 640,
            0x13 => {
                self.flag(CF, true);
                self.set8(4, 0x86)
            }
            0x14 | 0x17 => {
                // Serial and printer ports: report "device not ready".
                self.flag(CF, false);
                self.set8(4, 0x90)
            }
            0x15 => match ah {
                0x88 => self.r[AX] = 0,
                0xc0 | 0xc1 => self.set8(4, 0),
                _ => {
                    self.flag(CF, true);
                    self.set8(4, 0x86)
                }
            },
            0x16 => match ah {
                0 | 0x10 => {
                    let v = self.key_read(false);
                    if !self.waiting {
                        self.r[AX] = v
                    }
                }
                1 | 0x11 => {
                    let v = self.key_read(true);
                    self.r[AX] = v
                }
                2 | 18 => self.r[AX] = self.mem[0x417] as u16,
                5 => {
                    let v = self.key_read(true);
                    self.r[AX] = v >> 8;
                }
                _ => (),
            },
            0x1a => {
                self.flag(CF, false);
                match ah {
                    0 => {
                        self.r[CX] = (self.ticks >> 16) as u16;
                        self.r[DX] = self.ticks as u16;
                        self.set8(0, 0)
                    }
                    2 => {
                        self.r[CX] = 0x1200;
                        self.r[DX] = 0
                    }
                    4 => {
                        self.r[CX] = 0x1994;
                        self.r[DX] = 0x0101
                    }
                    _ => self.flag(CF, true),
                }
            }
            0x20 | 0x27 => self.exited = true,
            0x21 => self.dos()?,
            0x29 => self.tty(self.get8(0)),
            0x2f => self.set8(0, 0),
            0x33 => match self.r[AX] {
                0 | 0x21 => {
                    self.r[AX] = 0xffff;
                    self.r[BX] = 2;
                    self.bounds = [0, 639, 0, self.dimensions().1 as u16 - 1]
                }
                3 => {
                    self.r[BX] = self.mouse[2];
                    self.r[CX] = self.mouse[0];
                    self.r[DX] = self.mouse[1]
                }
                4 => {
                    self.mouse[0] = self.r[CX];
                    self.mouse[1] = self.r[DX]
                }
                7 => self.bounds[..2].copy_from_slice(&self.r[CX..=DX]),
                8 => self.bounds[2..].copy_from_slice(&self.r[CX..=DX]),
                0x24 => {
                    self.r[BX] = 0x0800;
                    self.r[CX] = 0x040c
                }
                _ => (),
            },
            0x67 => self.ems(),
            0x25 | 0x26 => {
                // Absolute disk read/write: the virtual drive has no sectors.
                // Real DOS leaves the pushed flags on the stack for the caller.
                self.push(self.flags);
                self.flag(CF, true);
                self.set8(4, 2);
                self.set8(0, 1)
            }
            // Break, critical-error and idle handlers return to the caller.
            0x23 | 0x24 | 0x2a | 0x28 | 0x1c | 3 => (),
            // Unknown BIOS vectors behave like a bare IRET stub.
            _ => (),
        }
        Ok(())
    }
    fn path(&self, a: usize) -> String {
        let bytes = self.mem[a..]
            .iter()
            .take(260)
            .take_while(|&&v| v != 0)
            .copied()
            .collect::<Vec<_>>();
        let name = String::from_utf8_lossy(&bytes).to_ascii_uppercase();
        let path = norm(name.trim_end_matches([' ', '.']));
        if name.starts_with(['\\', '/']) || name.contains(':') || self.cwd.is_empty() {
            path
        } else {
            format!("{}/{}", self.cwd, path)
        }
    }
    fn fail(&mut self, code: u16) {
        self.r[AX] = code;
        self.flag(CF, true)
    }
    fn allocation(&self) -> (u16, u16) {
        let mut best = (0, 0);
        let mut next = PSP as u32;
        for (&start, &size) in &self.blocks {
            if start as u32 > next + best.1 as u32 {
                best = (next as u16, (start as u32 - next - 1) as u16)
            }
            next = start as u32 + size as u32 + 1;
        }
        if next + (best.1 as u32) < 0xa000 {
            best = (next as u16, (0xa000 - next) as u16)
        }
        best
    }
    fn dos(&mut self) -> Res<()> {
        let ah = self.get8(4);
        let al = self.get8(0);
        let bx = self.r[BX];
        let dx = self.r[DX];
        let cx = self.r[CX] as usize;
        let a = addr(self.s[DS], dx);
        self.flag(CF, false);
        match ah {
            0 | 0x4c | 0x31 => self.exited = true,
            1 | 7 | 8 => {
                let v = self.key_read(false) as u8;
                if !self.waiting {
                    self.set8(0, v);
                    if ah == 1 {
                        self.tty(v)
                    }
                }
            }
            2 => {
                self.tty(dx as u8);
                self.set8(0, dx as u8)
            }
            6 => {
                if dx as u8 == 255 {
                    let v = self.keys.pop_front();
                    self.flag(ZF, v.is_none());
                    self.set8(0, v.unwrap_or(0) as u8)
                } else {
                    self.tty(dx as u8)
                }
            }
            9 => {
                for i in 0..65536 {
                    let c = self.mem[(a + i) & 0xfffff];
                    if c == b'$' {
                        break;
                    }
                    self.tty(c)
                }
                self.set8(0, 36)
            }
            0xb => self.set8(0, if self.keys.is_empty() { 0 } else { 255 }),
            0xc => self.keys.clear(),
            0xe => self.set8(0, 3),
            0x0f | 0x10 | 0x14 | 0x15 | 0x16 | 0x21 | 0x22 | 0x23 | 0x24 | 0x27 => self.fcb(ah, a),
            0x19 => self.set8(0, 2),
            0x1a => self.dta = a,
            0x25 => {
                // A scan already handled by the BIOS must not block a new IRQ1 handler.
                if al == 9 { self.ports[0x60] = 0; }
                self.put(al as usize * 4, dx);
                self.put(al as usize * 4 + 2, self.s[DS])
            }
            0x2a => {
                self.r[CX] = 1994;
                self.r[DX] = 257;
                self.set8(0, 6)
            }
            0x2c => {
                // The DOS clock runs on the 60 Hz frame clock, not on the
                // instruction budget. It starts at 12:00:00 so a program
                // sampling two reads never sees an all-zero time.
                let f = self.frames + 12 * 3600 * 60;
                let secs = f / 60;
                let hs = (f % 60) * 100 / 60;
                self.r[CX] = (((secs / 3600) % 24) as u16) << 8 | ((secs / 60) % 60) as u16;
                self.r[DX] = ((secs % 60) as u16) << 8 | hs as u16
            }
            0x2f => {
                self.s[ES] = (self.dta / 16) as u16;
                self.r[BX] = (self.dta % 16) as u16
            }
            0x30 => {
                self.r[AX] = 5;
                self.r[BX] = 0xff00;
                self.r[CX] = 0
            }
            0x33 => self.set8(2, 0),
            0x35 => {
                self.r[BX] = self.word(al as usize * 4);
                self.s[ES] = self.word(al as usize * 4 + 2)
            }
            0x36 => {
                self.r[AX] = 8;
                self.r[BX] = 0x4000;
                self.r[CX] = 512;
                self.r[DX] = 0x7000
            }
            0x3b => self.cwd = self.path(a),
            0x3c | 0x3d | 0x5b => {
                let name = self.path(a);
                if ah == 0x3d && !self.files.contains_key(&name) {
                    self.fail(2)
                } else if ah == 0x5b && self.files.contains_key(&name) {
                    self.fail(80)
                } else if let Some(h) = (5..self.word(addr(PSP, 0x32)).clamp(5, 255)).find(|h| !self.handles.contains_key(h)) {
                    if ah != 0x3d {
                        if self.files.len() >= 8192 {
                            self.fail(4);
                            return Ok(());
                        }
                        self.files.insert(name.clone(), Vec::new());
                    }
                    self.handles.insert(h, (name, 0));
                    self.r[AX] = h;
                } else {
                    self.fail(4)
                }
            }
            0x3e => {
                self.handles.remove(&bx);
            }
            0x3f | 0x40 => {
                if bx == 0 && ah == 0x3f {
                    let mut n = 0;
                    while n < cx {
                        let Some(v) = self.keys.pop_front() else {
                            break;
                        };
                        self.mem[(a + n) & 0xfffff] = v as u8;
                        n += 1;
                    }
                    if n == 0 {
                        self.waiting = true;
                    }
                    self.r[AX] = n as u16
                } else if bx == 1 || bx == 2 {
                    for j in 0..cx {
                        self.tty(self.mem[(a + j) & 0xfffff])
                    }
                    self.r[AX] = cx as u16
                } else if let Some(name) = self
                    .handles
                    .get(&bx)
                    .map(|(n, _)| n.clone())
                    .filter(|n| n.starts_with('\x01'))
                {
                    let console = if name == "\x012" || name == "\x013" || name == "\x014" {
                        1
                    } else {
                        0
                    };
                    if console == 1 || bx == 1 {
                        for j in 0..cx {
                            self.tty(self.mem[(a + j) & 0xfffff])
                        }
                        self.r[AX] = cx as u16
                    } else if ah == 0x3f {
                        let mut n = 0;
                        while n < cx {
                            let Some(v) = self.keys.pop_front() else {
                                break;
                            };
                            self.mem[(a + n) & 0xfffff] = v as u8;
                            n += 1;
                        }
                        if n == 0 {
                            self.waiting = true;
                        }
                        self.r[AX] = n as u16
                    } else {
                        self.fail(6)
                    }
                } else if let Some((name, pos)) = self.handles.get(&bx).cloned() {
                    let size = self.files[&name].len();
                    let n = if ah == 0x3f {
                        cx.min(size.saturating_sub(pos))
                    } else {
                        cx
                    };
                    if ah == 0x40
                        && (pos > LIMIT
                            || pos + n > size
                                && self.files.values().map(Vec::len).sum::<usize>() + pos + n
                                    - size
                                    > LIMIT)
                    {
                        self.fail(5);
                        return Ok(());
                    }
                    let f = self.files.get_mut(&name).unwrap();
                    if ah == 0x40 && (pos + n > size || n == 0) {
                        f.resize(pos + n, 0)
                    }
                    if ah == 0x3f && a < 0xb0000 && a+n > 0xa0000 {
                        let bytes = f[pos..pos+n].to_vec();
                        for (j, v) in bytes.into_iter().enumerate() {
                            self.vwrite(a+j, v);
                        }
                    } else {
                        for j in 0..n {
                            let p = (a + j) & 0xfffff;
                            if ah == 0x3f { self.mem[p] = f[pos+j]; }
                            else { f[pos+j] = self.mem[p]; }
                        }
                    }
                    self.handles.get_mut(&bx).unwrap().1 += n;
                    self.r[AX] = n as u16
                } else {
                    self.fail(6)
                }
            }
            0x41 => {
                let name = self.path(a);
                if self.handles.values().any(|(n, _)| n == &name) {
                    self.fail(5)
                } else if self.files.remove(&name).is_none() {
                    self.fail(2)
                }
            }
            0x42 => {
                if let Some((name, pos)) = self.handles.get_mut(&bx) {
                    let off = ((cx as i16 as i64) << 16) | dx as i64;
                    let to = off
                        + match al {
                            1 => *pos as i64,
                            2 => self.files[name].len() as i64,
                            _ => 0,
                        };
                    if (0..=LIMIT as i64).contains(&to) {
                        *pos = to as usize;
                        self.r[AX] = to as u16;
                        self.r[DX] = (to >> 16) as u16
                    } else {
                        self.fail(1)
                    }
                } else {
                    self.fail(6)
                }
            }
            0x43 => {
                if self.files.contains_key(&self.path(a)) {
                    self.r[CX] = 0
                } else {
                    self.fail(2)
                }
            }
            0x44 => self.r[DX] = if bx < 5 { 0x80d3 } else { 2 },
            0x45 | 0x46 => {
                let src = if ah == 0x45 { bx } else { self.r[CX] };
                let dst = if ah == 0x45 {
                    (5..=255u16).find(|h| !self.handles.contains_key(h))
                } else {
                    Some(self.r[CX])
                };
                // The standard handles are devices, not files: give the copy
                // a synthetic console entry so write/read route to the screen.
                let entry = if src < 5 {
                    Some((format!("\x01{}", src + 1), 0))
                } else {
                    self.handles.get(&src).cloned()
                };
                match (entry, dst) {
                    (Some(entry), Some(h)) => {
                        self.handles.insert(h, entry);
                        self.r[AX] = h
                    }
                    _ => self.fail(6),
                }
            }
            0x47 => {
                let a = addr(self.s[DS], self.r[SI]);
                for (i, b) in self.cwd.bytes().take(63).chain([0]).enumerate() {
                    self.mem[(a + i) & 0xfffff] = if b == 47 { 92 } else { b }
                }
            }
            0x48 => {
                let (start, size) = self.allocation();
                if bx > size || size == 0 {
                    self.r[BX] = size;
                    self.fail(8)
                } else {
                    self.blocks.insert(start, bx);
                    self.r[AX] = start
                }
            }
            0x49 => {
                self.blocks.remove(&self.s[ES]);
            }
            0x4a => {
                let s = self.s[ES];
                let next = self
                    .blocks
                    .keys()
                    .find(|&&k| k > s)
                    .map_or(0xa000, |k| k - 1);
                let max = next.saturating_sub(s);
                if bx > max {
                    self.r[BX] = max;
                    self.fail(8)
                } else {
                    self.blocks.insert(s, bx);
                    self.r[AX] = s
                }
            }
            0x4b => {
                let name = self.path(a);
                if al != 0 || !self.files.contains_key(&name) {
                    self.fail(2)
                } else if self.name == name || self.launches >= 8 {
                    return Err(format!("DOS extender required by {name}"));
                } else {
                    // Small DOS launchers often transfer control to a second executable.
                    // Keep the original media identity for save states.
                    let mut child = Self::boot(std::mem::take(&mut self.files), name)?;
                    child.id = self.id;
                    child.launches = self.launches + 1;
                    child.frames = self.frames;
                    *self = child;
                }
            }
            0x4e | 0x4f => {
                if ah == 0x4e {
                    let path = self.path(a);
                    self.search = self
                        .files
                        .keys()
                        .filter(|n| {
                            if let Some((l, r)) = path.split_once('*') {
                                n.starts_with(l) && (r == ".*" || n.ends_with(r))
                            } else {
                                **n == path
                            }
                        })
                        .rev()
                        .cloned()
                        .collect()
                }
                if let Some(n) = self.search.pop() {
                    let len = self.files.get(&n).map_or(0, Vec::len);
                    let d = self.dta;
                    self.mem[(d + 21) & 0xfffff] = 32;
                    self.put(d + 26, len as u16);
                    self.put(d + 28, (len >> 16) as u16);
                    for (i, v) in n
                        .rsplit('/')
                        .next()
                        .unwrap()
                        .bytes()
                        .take(12)
                        .chain([0])
                        .enumerate()
                    {
                        self.mem[(d + 30 + i) & 0xfffff] = v
                    }
                } else {
                    self.fail(18)
                }
            }
            0x67 => {
                if (5..=255).contains(&bx) { self.put(addr(PSP, 0x32), bx); }
                else { self.fail(4); }
            }
            0x51 | 0x62 => self.r[BX] = PSP,
            0x57 => {
                self.r[CX] = 0;
                self.r[DX] = 0x1c21
            }
            0xd | 0x1b | 0x2e | 0x39 | 0x4d | 0x58 | 0x68 => self.r[AX] = 0,
            _ => self.fail(1),
        }
        Ok(())
    }
}
