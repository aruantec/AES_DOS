//! Real-mode PC audio devices. All phases advance at the host mixer rate.
use super::*;
const RATE: u32 = 48_000;
const MULT: [f32; 16] = [
    0.5, 1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 10., 12., 12., 15., 15.,
];

/// Readback state of one PIT counter: the down-counter itself, a latched
/// copy and the byte-access sequencing.
pub(crate) struct PitRead {
    pub count: u16,
    pub latch: u16,
    pub latched: bool,
    pub read_hi: bool,
    pub frac: u32,
    pub access: u8,
}
impl Default for PitRead {
    fn default() -> Self {
        Self {
            count: 0,
            latch: 0,
            latched: false,
            read_hi: false,
            frac: 0,
            access: 3,
        }
    }
}
impl PitRead {
    /// Reload the counter with the divisor (0 means 65536).
    pub fn reload(&mut self, divisor: u16) {
        self.count = if divisor == 0 { 0 } else { divisor };
    }
    pub fn latch(&mut self) {
        self.latch = self.count;
        self.latched = true;
        self.read_hi = false;
    }
    /// Advance by one output sample (48 kHz; PIT clock 1.193182 MHz).
    pub fn advance(&mut self, divisor: u16) {
        let period = if divisor == 0 { 65536 } else { divisor as u32 };
        self.frac += 1193182;
        let step = self.frac / 48000;
        self.frac %= 48000;
        let mut v = self.count as i64 - step as i64;
        while v < 0 {
            v += period as i64
        }
        self.count = v as u16;
    }
    pub fn read(&mut self) -> u8 {
        let v = if self.latched { self.latch } else { self.count };
        match self.access {
            1 => {
                self.latched = false;
                v as u8
            }
            2 => {
                self.latched = false;
                (v >> 8) as u8
            }
            _ => {
                if self.read_hi {
                    self.read_hi = false;
                    self.latched = false;
                    (v >> 8) as u8
                } else {
                    self.read_hi = true;
                    v as u8
                }
            }
        }
    }
}

/// Envelope runs in attenuation units: 0 is full level, 511 is silence
/// (0.1875 dB per unit, 96 dB total). Attack, decay and release move
/// linearly in that domain, which gives the OPL2's dB-linear segment shape.
struct Operator {
    phase: f32,
    envelope: f32,
    stage: u8,
    last: f32,
}
impl Default for Operator {
    fn default() -> Self {
        Self {
            phase: 0.,
            envelope: 511.,
            stage: 0,
            last: 0.,
        }
    }
}
impl Operator {
    fn sample(
        &mut self,
        regs: &[u8],
        slot: usize,
        freq: f32,
        modulation: f32,
        ksr: f32,
        extra: f32,
    ) -> f32 {
        let kind = regs[0x20 + slot];
        let ad = regs[0x60 + slot];
        let sr = regs[0x80 + slot];
        // Logarithmic rate scale per 48 kHz sample, shifted by key scaling.
        let rate = |r: u8| {
            if r == 0 {
                0.
            } else {
                2f32.powf((r as f32 - 12. + ksr) * 0.8) / 9000.
            }
        };
        match self.stage {
            1 => {
                self.envelope -= 8176. * rate(ad >> 4);
                if self.envelope <= 0. {
                    self.envelope = 0.;
                    self.stage = 2;
                }
            }
            2 => {
                self.envelope += 185. * rate(sr >> 4);
                if kind & 32 != 0 {
                    let sustain = (sr >> 4) as f32 * 16.;
                    if self.envelope >= sustain {
                        self.envelope = sustain;
                        self.stage = 3;
                    }
                } else if self.envelope >= 511. {
                    self.envelope = 511.;
                    self.stage = 0;
                    return 0.;
                }
            }
            3 => {}
            4 => {
                self.envelope += 185. * rate(sr & 15);
                if self.envelope >= 511. {
                    self.envelope = 511.;
                    self.stage = 0;
                    return 0.;
                }
            }
            _ => return 0.,
        }
        let total_loss = (self.envelope + (regs[0x40 + slot] & 63) as f32 * 4. + extra).min(511.);
        let amp = 2f32.powf(-total_loss / 32.);
        self.phase = (self.phase + freq * MULT[(kind & 15) as usize] / RATE as f32).fract();
        let phase = (self.phase + modulation).rem_euclid(1.);
        let sine = (phase * std::f32::consts::TAU).sin();
        let wave = if regs[1] & 32 != 0 {
            regs[0xe0 + slot] & 3
        } else {
            0
        };
        let raw = match wave {
            1 => sine.max(0.),
            2 => sine.abs(),
            3 => {
                if phase % 0.5 < 0.25 {
                    sine.abs()
                } else {
                    0.
                }
            }
            _ => sine,
        };
        self.last = raw * amp;
        self.last
    }
}
impl Serialize for Operator {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (self.phase, self.envelope, self.stage, self.last).serialize(s)
    }
}
impl<'de> Deserialize<'de> for Operator {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (phase, envelope, stage, last) = Deserialize::deserialize(d)?;
        Ok(Self {
            phase,
            envelope,
            stage,
            last,
        })
    }
}

/// Frequency for one operator: F-Number shifted by the block, with the
/// OPL vibrato triangle applied when VIB and the global depth bit are set.
fn op_freq(
    regs: &[u8],
    slot: usize,
    fnum: u32,
    block: u32,
    vib_pos: u32,
    deep: bool,
) -> f32 {
    let mut f = fnum;
    if regs[0x20 + slot] & 0x40 != 0 {
        let range = (fnum >> 7) & 7;
        let r = if vib_pos & 3 == 0 {
            0
        } else if vib_pos & 1 != 0 {
            range >> 1
        } else {
            range
        };
        let r = if deep { r << 1 } else { r };
        f = if vib_pos & 4 != 0 {
            f.saturating_sub(r)
        } else {
            f + r
        };
    }
    (f << block) as f32 * (49716. / 1048576.)
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Sound {
    index: u8,
    regs: Vec<u8>,
    ops: [Operator; 18],
    countdown: [u32; 2],
    status: u8,
    active: u16,
    dma_high: bool,
    base: u16,
    count: u16,
    offset: u16,
    masked: bool,
    auto: bool,
    command: u8,
    needed: u8,
    arg: u16,
    replies: VecDeque<u8>,
    rate: u32,
    fraction: u32,
    block: u32,
    left: u32,
    repeat: bool,
    paused: bool,
    enabled: bool,
    dac: i16,
    pit_access: u8,
    pit_low: Option<u8>,
    pit_divisor: u16,
    pit_phase: u32,
    test_byte: u8,
    pending: bool,
    pub sources: u8,
    // LFO positions and PIT readback: not part of the save layout.
    #[serde(skip)]
    vib_phase: f32,
    #[serde(skip)]
    am_phase: f32,
    #[serde(skip)]
    ch0: PitRead,
}
impl Default for Sound {
    fn default() -> Self {
        Self {
            index: 0,
            regs: vec![0; 256],
            ops: Default::default(),
            countdown: [0; 2],
            status: 0,
            active: 0,
            dma_high: false,
            base: 0,
            count: 0,
            offset: 0,
            masked: true,
            auto: false,
            command: 0,
            needed: 0,
            arg: 0,
            replies: VecDeque::new(),
            rate: 11025,
            fraction: 0,
            block: 0,
            left: 0,
            repeat: false,
            paused: false,
            enabled: false,
            dac: 0,
            pit_access: 3,
            pit_low: None,
            pit_divisor: 0,
            pit_phase: 0,
            test_byte: 0,
            pending: false,
            sources: 0,
            vib_phase: 0.,
            am_phase: 0.,
            ch0: PitRead::default(),
        }
    }
}
impl Sound {
    pub fn valid(&self) -> bool {
        self.regs.len() == 256
            && self.needed <= 2
            && self.rate <= 1_000_000
            && self.fraction < RATE
            && self.replies.len() <= 16
            && self.active < 512
    }
    fn fm_write(&mut self, x: u8) {
        let r = self.index as usize;
        if r == 4 && x & 128 != 0 {
            self.status = 0;
            return;
        }
        let old = self.regs[r];
        self.regs[r] = x;
        match r {
            4 => {
                for i in 0..2 {
                    let mask = 64 >> i;
                    if x & mask != 0 {
                        self.status &= !mask;
                    }
                    if x & (1 << i) == 0 {
                        self.countdown[i] = 0;
                    } else if old & (1 << i) == 0 {
                        self.countdown[i] = (256 - self.regs[2 + i] as u32) * [384, 1536][i];
                    }
                }
            }
            0xb0..=0xb8 if (x ^ old) & 32 != 0 => {
                let channel = r - 0xb0;
                // In rhythm mode channels 6-8 belong to the percussion
                // instruments and ignore melodic key-on bits.
                if channel < 6 || self.regs[0xbd] & 0x20 == 0 {
                    for o in &mut self.ops[channel * 2..channel * 2 + 2] {
                        if x & 32 != 0 {
                            o.stage = 1;
                            self.active |= 1 << channel;
                        } else if o.stage != 0 {
                            o.stage = 4;
                        }
                    }
                }
            }
            0xbd => {
                // Rhythm instrument key bits: HH=1, CY=2, TOM=4, SD=8, BD=16.
                // A rising bit keys the instrument's operator(s) on; a
                // falling bit releases them. BD uses both operators of
                // channel 6, the other four are single operators of the
                // channels' two slots.
                for (bit, ch, which) in [
                    (0x01, 7, 1),
                    (0x02, 8, 1),
                    (0x04, 8, 0),
                    (0x08, 7, 0),
                    (0x10, 6, 0),
                ] {
                    let rising = x & bit != 0 && old & bit == 0;
                    let falling = x & bit == 0 && old & bit != 0;
                    if !rising && !falling {
                        continue;
                    }
                    let range = if ch == 6 { 0..2 } else { which..which + 1 };
                    for j in range {
                        let o = &mut self.ops[ch * 2 + j];
                        if rising {
                            o.stage = 1;
                        } else if o.stage != 0 {
                            o.stage = 4;
                        }
                    }
                    if rising {
                        self.active |= 1 << ch;
                    }
                }
            }
            _ => {}
        }
    }
    fn fm(&mut self) -> i32 {
        // Tremolo (AM) at 3.7 Hz and vibrato at 6.4 Hz run on the OPL2's
        // two LFOs; both are gated by reg 0xBD bits 6/7.
        self.vib_phase = (self.vib_phase + 6.4 / RATE as f32).fract();
        self.am_phase = (self.am_phase + 3.7 / RATE as f32).fract();
        let bd = self.regs[0xbd];
        let rhythm = bd & 0x20 != 0;
        let am_depth = if bd & 0x80 != 0 { 26. } else { 5. };
        let vib_deep = bd & 0x40 != 0;
        let vib_pos = ((self.vib_phase * 8.) as u32) & 7;
        let tri = {
            let t = (self.am_phase * 2.).fract();
            if t < 0.5 {
                t * 2.
            } else {
                2. - t * 2.
            }
        };
        let mut mix = 0.;
        let mut active = self.active;
        let mut done = 0u16;
        while active != 0 {
            let ch = active.trailing_zeros() as usize;
            active &= active - 1;
            if rhythm && ch >= 6 {
                if self.ops[ch * 2].stage == 0 && self.ops[ch * 2 + 1].stage == 0 {
                    done |= 1 << ch;
                }
                continue;
            }
            let slot = ch / 3 * 8 + ch % 3;
            let hi = self.regs[0xb0 + ch];
            let block = ((hi >> 2) & 7) as u32;
            let fnum = self.regs[0xa0 + ch] as u32 | ((hi as u32 & 3) << 8);
            let ksc = ((block << 1) | (fnum >> 9)) as f32 * 0.03125;
            let f_mod = op_freq(&self.regs, slot, fnum, block, vib_pos, vib_deep);
            let f_car = op_freq(&self.regs, slot + 3, fnum, block, vib_pos, vib_deep);
            let ksr = |s: usize| {
                if self.regs[0x20 + s] & 0x10 != 0 {
                    ksc
                } else {
                    0.
                }
            };
            let am = |s: usize| {
                if self.regs[0x20 + s] & 0x80 != 0 {
                    tri * am_depth
                } else {
                    0.
                }
            };
            let conn = self.regs[0xc0 + ch];
            let fb = (conn >> 1) & 7;
            let feedback = if fb == 0 {
                0.
            } else {
                self.ops[ch * 2].last * (1 << fb) as f32 / 64.
            };
            let additive = conn & 1 != 0;
            let modulator = self.ops[ch * 2].sample(
                &self.regs,
                slot,
                f_mod,
                feedback,
                ksr(slot),
                am(slot),
            );
            let carrier = self.ops[ch * 2 + 1].sample(
                &self.regs,
                slot + 3,
                f_car,
                if additive { 0. } else { modulator * 1.5 },
                ksr(slot + 3),
                am(slot + 3),
            );
            mix += carrier;
            if additive {
                mix += modulator;
            }
            if self.ops[ch * 2].stage == 0 && self.ops[ch * 2 + 1].stage == 0 {
                done |= 1 << ch;
            }
        }
        if rhythm {
            for ch in 6..9 {
                if self.active & (1 << ch) != 0 {
                    mix += self.rhythm_voice(ch, vib_pos, vib_deep, tri, am_depth);
                }
            }
        }
        self.active &= !done;
        (mix * 3200.) as i32
    }
    /// One percussion voice: BD is a two-operator channel on channels 6;
    /// HH/SD (channel 7) and TOM/CY (channel 8) output each operator
    /// directly without modulation.
    fn rhythm_voice(
        &mut self,
        ch: usize,
        vib_pos: u32,
        vib_deep: bool,
        tri: f32,
        am_depth: f32,
    ) -> f32 {
        let slot = ch / 3 * 8 + ch % 3;
        let hi = self.regs[0xb0 + ch];
        let block = ((hi >> 2) & 7) as u32;
        let fnum = self.regs[0xa0 + ch] as u32 | ((hi as u32 & 3) << 8);
        let ksc = ((block << 1) | (fnum >> 9)) as f32 * 0.03125;
        if ch == 6 {
            let f_mod = op_freq(&self.regs, slot, fnum, block, vib_pos, vib_deep);
            let f_car = op_freq(&self.regs, slot + 3, fnum, block, vib_pos, vib_deep);
            let ksr = |s: usize| {
                if self.regs[0x20 + s] & 0x10 != 0 {
                    ksc
                } else {
                    0.
                }
            };
            let am = |s: usize| {
                if self.regs[0x20 + s] & 0x80 != 0 {
                    tri * am_depth
                } else {
                    0.
                }
            };
            let conn = self.regs[0xc0 + ch];
            let fb = (conn >> 1) & 7;
            let feedback = if fb == 0 {
                0.
            } else {
                self.ops[ch * 2].last * (1 << fb) as f32 / 64.
            };
            let m = self.ops[ch * 2].sample(
                &self.regs,
                slot,
                f_mod,
                feedback,
                ksr(slot),
                am(slot),
            );
            return self.ops[ch * 2 + 1].sample(
                &self.regs,
                slot + 3,
                f_car,
                m * 1.5,
                ksr(slot + 3),
                am(slot + 3),
            );
        }
        let mut out = 0.;
        for which in 0..2 {
            let s = slot + if which == 0 { 0 } else { 3 };
            let f = op_freq(&self.regs, s, fnum, block, vib_pos, vib_deep);
            let ksr = if self.regs[0x20 + s] & 0x10 != 0 { ksc } else { 0. };
            let am = if self.regs[0x20 + s] & 0x80 != 0 {
                tri * am_depth
            } else {
                0.
            };
            out += self.ops[ch * 2 + which].sample(&self.regs, s, f, 0., ksr, am);
        }
        out
    }
    fn raise(&mut self) {
        self.pending = true;
    }
    fn dsp(&mut self, x: u8) {
        if self.needed != 0 {
            self.needed -= 1;
            if self.needed != 0 {
                self.arg = x as u16;
                return;
            }
            let n = (self.arg | (x as u16) << 8) as u32 + 1;
            match self.command {
                0x10 => self.dac = (x as i16 - 128) * 128,
                0x40 => self.rate = 1_000_000 / (256 - x as u32),
                0x48 => self.block = n,
                0x14 => {
                    self.left = n;
                    self.repeat = false;
                    self.paused = false;
                    self.fraction = 0;
                }
                0xe4 => self.test_byte = x,
                0xe0 => self.replies.push_back(!x),
                _ => {}
            }
        } else {
            self.command = x;
            self.needed = match x {
                0x10 | 0x40 | 0xe0 | 0xe4 => 1,
                0x14 | 0x48 => 2,
                _ => 0,
            };
            match x {
                0x1c | 0x90 | 0x91 => {
                    self.left = self.block;
                    self.repeat = x != 0x91;
                    self.paused = false;
                    self.fraction = 0;
                }
                0xd0 => self.paused = true,
                0xd1 => self.enabled = true,
                0xd3 => self.enabled = false,
                0xd4 => self.paused = false,
                0xda => self.repeat = false,
                0xe8 => self.replies.push_back(self.test_byte),
                0xd8 => self.replies.push_back(if self.enabled { 255 } else { 0 }),
                0xe1 => self.replies.extend([2, 1]),
                0xf2 => self.raise(),
                _ => {}
            }
        }
        self.replies.truncate(16);
    }
    pub fn write(&mut self, p: u16, x: u8, old: u8) {
        match p {
            0x43 if x >> 6 == 0 => {
                let access = (x >> 4) & 3;
                if access == 0 {
                    self.ch0.latch();
                } else {
                    self.pit_access = access;
                    self.pit_low = None;
                    self.ch0.access = access;
                    self.ch0.read_hi = false;
                }
            }
            0x40 => {
                self.pit_divisor = match self.pit_access {
                    1 => x as u16,
                    2 => (x as u16) << 8,
                    _ => match self.pit_low.take() {
                        None => {
                            self.pit_low = Some(x);
                            return;
                        }
                        Some(lo) => u16::from_le_bytes([lo, x]),
                    },
                };
                self.pit_phase = 0;
                self.ch0.reload(self.pit_divisor);
            }
            0x388 | 0x228 | 0x220 => self.index = x,
            0x389 | 0x229 | 0x221 => self.fm_write(x),
            0x226 if old & 1 != 0 && x & 1 == 0 => {
                self.needed = 0;
                self.left = 0;
                self.dac = 0;

                self.pending = false;
                self.enabled = false;
                self.paused = false;
                self.rate = 11025;
                self.replies.clear();
                self.replies.push_back(0xaa);
            }
            0x22c => self.dsp(x),
            0xc => self.dma_high = false,
            0xa if x & 3 == 1 => self.masked = x & 4 != 0,
            0xb if x & 3 == 1 => self.auto = x & 16 != 0,
            2 | 3 => {
                let v = if p == 2 {
                    &mut self.base
                } else {
                    &mut self.count
                };
                if self.dma_high {
                    *v = (*v & 255) | ((x as u16) << 8);
                } else {
                    *v = x as u16;
                }
                self.dma_high = !self.dma_high;
                self.offset = 0;
            }
            _ => {}
        }
    }
    pub fn pit_read(&mut self) -> u8 {
        self.ch0.read()
    }
    pub fn read(&mut self, p: u16) -> u8 {
        match p {
            0x388 | 0x228 | 0x220 => self.status | if self.status != 0 { 0x80 } else { 0 },
            0x22a => self.replies.pop_front().unwrap_or(0xff),
            0x22e => {
                self.pending = false;
                if self.replies.is_empty() { 0 } else { 128 }
            }
            2 | 3 => {
                let n = if p == 2 {
                    self.base.wrapping_add(self.offset)
                } else {
                    self.count.wrapping_sub(self.offset)
                };
                self.dma_high = !self.dma_high;
                if self.dma_high {
                    n as u8
                } else {
                    (n >> 8) as u8
                }
            }
            _ => 0,
        }
    }
    pub fn sample(&mut self, mem: &[u8], page: u8, speaker: i32) -> i16 {
        self.ch0.advance(self.pit_divisor);
        for i in 0..2 {
            if self.countdown[i] > 0 {
                if self.countdown[i] <= 100 {
                    if self.regs[4] & (64 >> i) == 0 {
                        self.status |= 64 >> i;
                    }
                    self.countdown[i] += (256 - self.regs[2 + i] as u32) * [384, 1536][i];
                }
                self.countdown[i] -= 100;
            }
        }
        if self.left > 0 && !self.paused && !self.masked {
            self.fraction += self.rate;
            while self.fraction >= RATE && self.left > 0 && !self.masked {
                self.fraction -= RATE;
                let address =
                    ((page as usize & 15) << 16) | self.base.wrapping_add(self.offset) as usize;
                self.dac = (mem[address] as i16 - 128) * 128;
                if self.offset == self.count {
                    self.offset = 0;
                    self.masked = !self.auto;
                } else {
                    self.offset = self.offset.wrapping_add(1);
                }
                self.left -= 1;
                if self.left == 0 {
                    self.raise();
                    if self.repeat {
                        self.left = self.block;
                    }
                }
            }
            self.fraction %= RATE;
        } else if self.paused || self.left == 0 && self.command != 0x10 {
            self.dac = (self.dac as i32 * 127 / 128) as i16;
        }
        let pcm = if self.enabled && !self.paused {
            self.dac as i32
        } else {
            0
        };
        let fm = self.fm();
        if speaker != 0 {
            self.sources |= 1;
        }
        if fm != 0 {
            self.sources |= 2;
        }
        if pcm != 0 {
            self.sources |= 4;
        }
        (speaker + pcm + fm).clamp(-32768, 32767) as i16
    }
    // Music drivers reprogram PIT channel zero for their own sequencers.
    pub fn timer_tick(&mut self) -> bool {
        let period = RATE
            * if self.pit_divisor == 0 {
                65536
            } else {
                self.pit_divisor as u32
            };
        self.pit_phase = self.pit_phase.wrapping_add(1193182);
        if self.pit_phase < period {
            return false;
        }
        self.pit_phase %= period;
        true
    }

    pub fn take_irq(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pit(count: u16) -> PitRead {
        PitRead {
            count,
            ..Default::default()
        }
    }

    #[test]
    fn pit_counters_latch_and_count_down() {
        // Direct reads return the live down-counter low byte, then high byte.
        let mut p = pit(0x1234);
        assert_eq!(p.read(), 0x34);
        assert_eq!(p.read(), 0x12);
        // A latch freezes the value regardless of later counting.
        p.latch();
        p.advance(1000);
        assert_eq!(p.read(), 0x34);
        assert_eq!(p.read(), 0x12);
        // Unlatched read now shows the decremented count (0x1234 - ~249).
        let lo = p.read();
        let hi = p.read();
        let v = (hi as u16) << 8 | lo as u16;
        assert!(v < 0x1234 && v > 0x1000, "counter did not count down: {v:04x}");
        // Reload restores the divisor.
        p.reload(0x1000);
        assert_eq!(p.read(), 0x00);
        assert_eq!(p.read(), 0x10);
        // Counting wraps around the reload value.
        let mut w = pit(0x10);
        w.advance(0x10);
        assert!((w.read() as u16) < 0x11);
    }

    #[test]
    fn pit_channel_zero_ports_drive_readback() {
        let mut s = Sound::default();
        s.write(0x43, 0xB0, 0); // channel 0, lo/hi access
        s.write(0x40, 0xD0, 0);
        s.write(0x40, 0x07, 0); // divisor 2000
        assert_eq!(s.pit_read(), 0xD0);
        assert_eq!(s.pit_read(), 0x07);
        for _ in 0..10 {
            s.sample(&[0; 65536], 0, 0);
        }
        // 10 samples = ~249 PIT ticks -> 2000 - 249 = 1751 (0x06D7).
        let lo = s.pit_read();
        let hi = s.pit_read();
        let v = (hi as u16) << 8 | lo as u16;
        assert!(v < 2000 && v > 1700, "unexpected counter {v}");
        // Latch command freezes it for a stable two-byte read.
        s.write(0x43, 0x00, 0);
        let lo = s.pit_read();
        let hi = s.pit_read();
        let frozen = (hi as u16) << 8 | lo as u16;
        for _ in 0..5 {
            s.sample(&[0; 65536], 0, 0);
        }
        // The counter kept running while latched; a new latch reads lower.
        s.write(0x43, 0x00, 0);
        let lo = s.pit_read();
        let hi = s.pit_read();
        let again = (hi as u16) << 8 | lo as u16;
        assert!(again < frozen, "counter did not advance while latched");
        let drop = frozen - again;
        assert!((100..150).contains(&drop), "unexpected advance {drop}");
    }
}
