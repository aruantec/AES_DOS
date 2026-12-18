//! DOS 1.x fixed-record file control blocks. The DTA and FCB reside in guest RAM.
use super::*;

impl Machine {
    pub(crate) fn fcb(&mut self, op: u8, mut a: usize) {
        self.set8(0, 0xff);
        if self.mem[a] == 0xff {
            a = (a + 7) & 0xfffff;
        }
        if a + 37 > self.mem.len() {
            return;
        }
        let field = |range| {
            String::from_utf8_lossy(&self.mem[range])
                .trim()
                .to_ascii_uppercase()
        };
        let mut name = field(a + 1..a + 9);
        let ext = field(a + 9..a + 12);
        if !ext.is_empty() {
            name.push('.');
            name.push_str(&ext);
        }
        if !self.cwd.is_empty() {
            name = format!("{}/{}", self.cwd, name);
        }
        if op == 0x16 && (self.files.contains_key(&name) || self.files.len() < 8192) {
            self.files.insert(name.clone(), Vec::new());
        }
        let Some(len) = self.files.get(&name).map(Vec::len) else {
            return;
        };
        let size = self.word(a + 14) as usize;
        let seq = self.word(a + 12) as usize * 128 + self.mem[a + 32] as usize;
        let record = if matches!(op, 0x21 | 0x22 | 0x27) {
            self.word(a + 33) as usize
                | ((self.mem[a + 35] as usize) << 16)
                | if size < 64 {
                    (self.mem[a + 36] as usize) << 24
                } else {
                    0
                }
        } else {
            seq
        };
        let mut status = 0;
        match op {
            0x0f | 0x16 => {
                if self.mem[a] == 0 {
                    self.mem[a] = 3;
                }
                self.put(a + 12, 0);
                self.put(a + 14, 128);
                self.put(a + 16, len as u16);
                self.put(a + 18, (len >> 16) as u16);
                self.mem[a + 32] = 0;
            }
            0x10 => {}
            0x27 => {
                let records = self.r[CX] as usize;
                self.r[CX] = 0;
                let d = self.dta;
                let pos = record * size;
                if size == 0 || size * records > 65536 || d + size * records > self.mem.len() {
                    self.set8(0, 2);
                    return;
                }
                let bytes = len.saturating_sub(pos).min(size * records);
                let actual = bytes.div_ceil(size);
                if bytes > 0 {
                    self.mem[d..d + bytes].copy_from_slice(&self.files[&name][pos..pos + bytes]);
                    self.mem[d + bytes..d + actual * size].fill(0);
                }
                let next = record + actual;
                self.put(a + 12, (next / 128) as u16);
                self.mem[a + 32] = (next % 128) as u8;
                self.put(a + 33, next as u16);
                self.mem[a + 35] = (next >> 16) as u8;
                if size < 64 {
                    self.mem[a + 36] = (next >> 24) as u8;
                }
                self.r[CX] = actual as u16;
                if bytes % size != 0 {
                    status = 3;
                } else if actual < records {
                    status = 1;
                }
            }
            0x23 | 0x24 => {
                let n = if op == 0x23 {
                    len.div_ceil(size.max(1))
                } else {
                    seq
                };
                self.put(a + 33, n as u16);
                self.mem[a + 35] = (n >> 16) as u8;
                if size < 64 {
                    self.mem[a + 36] = (n >> 24) as u8;
                }
            }
            _ => {
                let pos = record * size;
                let end = pos + size;
                let d = self.dta;
                if size == 0 || d + size > self.mem.len() {
                    self.set8(0, 2);
                    return;
                }
                if op == 0x14 || op == 0x21 {
                    if pos >= len {
                        self.set8(0, 1);
                        return;
                    }
                    let count = size.min(len - pos);
                    self.mem[d..d + count].copy_from_slice(&self.files[&name][pos..pos + count]);
                    if count < size {
                        self.mem[d + count..d + size].fill(0);
                        status = 3;
                    }
                } else {
                    if end > LIMIT
                        || end > len
                            && self.files.values().map(Vec::len).sum::<usize>() + end - len > LIMIT
                    {
                        self.set8(0, 1);
                        return;
                    }
                    let data = self.files.get_mut(&name).unwrap();
                    if end > len {
                        data.resize(end, 0);
                    }
                    data[pos..end].copy_from_slice(&self.mem[d..d + size]);
                    self.put(a + 16, len.max(end) as u16);
                    self.put(a + 18, (len.max(end) >> 16) as u16);
                }
                let next = record + usize::from(op < 0x20);
                self.put(a + 12, (next / 128) as u16);
                self.mem[a + 32] = (next % 128) as u8;
            }
        }
        self.set8(0, status);
    }
}
