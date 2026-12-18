use aruanbox::Machine;

fn out(code: &mut Vec<u8>, port: u16, value: u8) {
    code.extend([0xba, port as u8, (port >> 8) as u8, 0xb0, value, 0xee]);
}
fn start(mut code: Vec<u8>) -> Machine {
    code.extend([0xeb, 0xfe]);
    Machine::from_bytes("AUDIO.COM", code).unwrap()
}

#[test]
fn fm_note_and_state_restore() {
    let mut code = vec![];
    for (r, v) in [
        (0x20, 1),
        (0x23, 0x21),
        (0x40, 63),
        (0x60, 0xf0),
        (0x63, 0xf0),
        (0x80, 0x0f),
        (0x83, 0x0f),
        (0xa0, 0x44),
        (0xb0, 0x32),
    ] {
        out(&mut code, 0x388, r);
        out(&mut code, 0x389, v);
    }
    let mut m = start(code);
    let mut samples = vec![];
    m.run_frame(&mut samples);
    let state = m.save_state();
    m.run_frame(&mut samples);
    assert_eq!(m.audio_sources(), 2);
    assert!(samples.iter().any(|&v| v < -1000) && samples.iter().any(|&v| v > 1000));
    let expected = samples.clone();
    m.load_state(&state).unwrap();
    m.run_frame(&mut samples);
    assert_eq!(expected, samples);
}

#[test]
fn dsp_reset_and_dma_playback() {
    let mut code = vec![];
    out(&mut code, 0x226, 1);
    out(&mut code, 0x226, 0);
    // IN AL,DX from the DSP read port, stop on a wrong reset response.
    code.extend([0xba, 0x2a, 2, 0xec, 0x3c, 0xaa, 0x74, 2, 0xcd, 0x20]);
    // Repeat a four-sample unsigned waveform from PSP:0200 via DMA channel 1.
    for (p, v) in [
        (0x0c, 0),
        (0x0b, 0x59),
        (2, 0),
        (2, 2),
        (3, 3),
        (3, 0),
        (0x83, 1),
        (0xa, 1),
    ] {
        out(&mut code, p, v);
    }
    for x in [0xd1, 0x40, 156, 0x48, 3, 0, 0x1c] {
        out(&mut code, 0x22c, x);
    }
    code.extend([0xeb, 0xfe]);
    code.resize(256, 0);
    code.extend([0, 128, 255, 128]);
    let mut m = start(code);
    let mut samples = vec![];
    m.run_frame(&mut samples);
    assert!(!m.exited && m.fault.is_none());
    assert_eq!(m.audio_sources(), 4);
    assert!(samples.contains(&-16384) && samples.contains(&16256));
    let saved = m.save_state();
    m.run_frame(&mut samples);
    let expected = samples.clone();
    m.load_state(&saved).unwrap();
    m.run_frame(&mut samples);
    assert_eq!(expected, samples);
}

#[test]
fn silent_game_stays_silent() {
    let mut samples = vec![];
    let mut m = start(vec![]);
    m.run_frame(&mut samples);
    assert_eq!(m.audio_sources(), 0);
    assert_eq!(samples, vec![0; 1600]);
}

#[test]
#[ignore = "ARUANBOX_FM points to Air Bucks v1.2"]
fn air_bucks_fm() {
    let path = std::env::var("ARUANBOX_FM").unwrap();
    let mut m = Machine::load(std::path::Path::new(&path)).unwrap();
    let mut samples = vec![];
    let mut frames = 0;
    for _ in 0..125 {
        m.run_frame(&mut samples);
        if samples.windows(2).any(|p| p[0] != p[1]) {
            frames += 1;
        }
    }
    assert!(
        frames > 30 && m.audio_sources() & 2 != 0 && m.fault.is_none(),
        "{}",
        m.debug_report()
    );
}

#[test]
#[ignore = "ARUANBOX_PCM points to Andromedas Erbe Teil 1 (1994)"]
fn andromedas_erbe_pcm() {
    let path = std::env::var("ARUANBOX_PCM").unwrap();
    let mut m = Machine::load(std::path::Path::new(&path)).unwrap();
    let mut samples = vec![];
    let mut frames = 0;
    for i in 0..125 {
        if i == 60 || i == 120 {
            m.key(28, 13, true);
            m.key(28, 13, false);
        }
        m.run_frame(&mut samples);
        if samples.windows(2).any(|p| p[0] != p[1]) {
            frames += 1;
        }
    }
    assert!(
        frames > 10 && m.audio_sources() & 4 != 0 && m.fault.is_none(),
        "{}",
        m.debug_report()
    );
}
