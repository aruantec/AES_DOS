//! Real-mode PC audio devices. All phases advance at the host mixer rate.
use super::*;
const RATE: u32 = 48_000;
const MULT: [f32; 16] = [
    0.5, 1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 10., 12., 12., 15., 15.,
];

#[derive(Default, Serialize, Deserialize)]
struct Operator {
    phase: f32,
    envelope: f32,
    stage: u8,
    last: f32,
}
impl Operator {
    fn sample(&mut self, regs: &[u8], slot: usize, freq: f32, modulation: f32) -> f32 {
        if self.stage == 0 {
            return 0.;
        }
        let kind = regs[0x20 + slot];
        let ad = regs[0x60 + slot];
        let sr = regs[0x80 + slot];
        // Approximate logarithmic rate scale, in samples at 48 kHz.
        let rate = |r: u8| {
            if r == 0 {
                0.
            } else {
                2f32.powf((r as f32 - 12.) * 0.8) / 9000.
            }
        };
        match self.stage {
            1 => {
                self.envelope += rate(ad >> 4) * 16.;
                if self.envelope >= 1. {
                    self.envelope = 1.;
                    self.stage = 2;
                }
            }
            2 => {
                self.envelope *= 1. - rate(ad & 15) * 4.;
                if self.envelope <= 2f32.powf(-0.5 * (sr >> 4) as f32) {
                    self.stage = if kind & 32 != 0 { 3 } else { 4 };
                }
            }
            4 => {
                self.envelope *= 1. - rate(sr & 15) * 4.;
                if self.envelope < 0.0001 {
                    self.stage = 0;
                }
            }
            _ => {}
        }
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
        self.last = raw * self.envelope * 2f32.powf(-((regs[0x40 + slot] & 63) as f32) / 8.);
        self.last
    }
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
                for o in &mut self.ops[channel * 2..channel * 2 + 2] {
                    if x & 32 != 0 {
                        *o = Operator {
                            stage: 1,
                            ..Default::default()
                        };
                        self.active |= 1 << channel;
                    } else if o.stage != 0 {
                        o.stage = 4;
                    }
                }
            }
            _ => {}
        }
    }
    fn fm(&mut self) -> i32 {
        let mut mix = 0.;
        let mut active = self.active;
        while active != 0 {
            let ch = active.trailing_zeros() as usize;
            active &= active - 1;
            let slot = ch / 3 * 8 + ch % 3;
            let hi = self.regs[0xb0 + ch];
            let fnum = self.regs[0xa0 + ch] as u32 | ((hi as u32 & 3) << 8);
            let freq = (fnum << ((hi >> 2) & 7)) as f32 * (49716. / 1048576.);
            let conn = self.regs[0xc0 + ch];
            let fb = (conn >> 1) & 7;
            let m = &mut self.ops[ch * 2];
            let feedback = if fb == 0 {
                0.
            } else {
                m.last * (1 << fb) as f32 / 64.
            };
            let modulator = m.sample(&self.regs, slot, freq, feedback);
            let carrier = &mut self.ops[ch * 2 + 1];
            let additive = conn & 1 != 0;
            mix += carrier.sample(
                &self.regs,
                slot + 3,
                freq,
                if additive { 0. } else { modulator * 1.5 },
            );
            if additive {
                mix += modulator;
            }
            if carrier.stage == 0 && (!additive || self.ops[ch * 2].stage == 0) {
                self.active &= !(1 << ch);
            }
        }
        (mix * 3200.) as i32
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
            0x43 if x >> 6 == 0 && x & 0x30 != 0 => {
                self.pit_access = (x >> 4) & 3;
                self.pit_low = None;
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
