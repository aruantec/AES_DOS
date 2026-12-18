use aruanbox::Machine;

#[test]
#[ignore = "set ARUANBOX_GAME to Arcade Volleyball (1988)"]
fn serve_score_audio_and_clean_court() {
    let path = std::env::var("ARUANBOX_GAME").unwrap();
    let mut m = Machine::load(std::path::Path::new(&path)).unwrap();
    let mut audio = vec![];
    let mut idle = vec![];
    for frame in 1..=60 {
        if frame == 40 {
            m.key(28, 13, true);
            m.key(28, 13, false);
        }
        m.run_frame(&mut audio);
    }
    m.render(&mut idle);
    assert_eq!(m.dimensions(), (320, 200));
    let state = m.save_state();
    let play = |m: &mut Machine, serve: bool| {
        let mut pcm = vec![];
        let mut audio = vec![];
        let mut pixels = vec![];
        for frame in 61..=300 {
            if serve && matches!(frame, 70 | 95 | 140 | 160) {
                m.key(45, b'x', matches!(frame, 70 | 140));
            }
            m.run_frame(&mut audio);
            assert!(m.fault.is_none() && !m.exited);
            pcm.extend_from_slice(&audio);
            if serve && matches!(frame, 200 | 250 | 300) {
                m.render(&mut pixels);
                // The old ball position must have cleared after the serve.
                for y in 135..156 {
                    assert!(pixels[y * 320 + 65..y * 320 + 91].iter().all(|&p| p == 0));
                }
            }
        }
        m.render(&mut pixels);
        (pixels, pcm)
    };
    let rally = play(&mut m, true);
    assert_ne!(&idle[..3200], &rally.0[..3200], "scoreboard unchanged");
    assert!(rally.1.windows(2).filter(|p| p[0] != p[1]).count() > 10);
    m.load_state(&state).unwrap();
    assert!(
        play(&mut m, true) == rally,
        "frame or audio differed on replay"
    );
    m.load_state(&state).unwrap();
    let control = play(&mut m, false);
    assert_eq!(&idle[..3200], &control.0[..3200]);
    assert!(control.1.iter().all(|&v| v == 0));
}
