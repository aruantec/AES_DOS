use aruanbox::Machine;

fn run(bytes: &[u8]) -> Machine {
    let mut m = Machine::from_bytes("TEST.COM", bytes.to_vec()).unwrap();
    m.run_frame(&mut vec![]);
    assert!(m.fault.is_none(), "{}", m.debug_report());
    m
}
#[test]
fn keyboard_state_roundtrip_and_rejection() {
    let program = [0xb4, 0, 0xcd, 0x16, 0xb4, 14, 0xcd, 0x10, 0xcd, 0x20];
    let mut m = run(&program);
    assert!(!m.exited);
    let before = m.save_state();
    m.key(30, b'a', true);
    m.run_frame(&mut vec![]);
    assert!(m.exited && m.text().starts_with('a'));
    let after = m.save_state();
    m.load_state(&before).unwrap();
    m.key(30, b'a', true);
    m.run_frame(&mut vec![]);
    assert_eq!(m.save_state(), after);
    assert!(m.load_state(&before[..80]).is_err());
    assert_eq!(m.save_state(), after);
    assert!(run(&[0xcd, 0x20]).load_state(&before).is_err());
}
#[test]
fn vga_dword_string_and_speaker() {
    let m = run(&[
        0xb8, 19, 0, 0xcd, 16, 0xb8, 0, 0xa0, 0x8e, 0xc0, 0x31, 0xff, 0x66, 0xb8, 1, 2, 3, 4, 0xb9,
        2, 0, 0xf3, 0x66, 0xab, 0xb0, 0x40, 0xe6, 0x42, 0xb0, 0x04, 0xe6, 0x42, 0xb0, 3, 0xe6,
        0x61, 0xeb, 0xfe,
    ]);
    let mut pixels = vec![];
    m.render(&mut pixels);
    assert_eq!(&pixels[..4], &[0xaa, 0xaa00, 0xaaaa, 0xaa0000]);
    assert_eq!(&pixels[..4], &pixels[4..8]);
    let mut audio = vec![];
    let mut m = m;
    m.run_frame(&mut audio);
    assert_eq!(audio.len(), 1600);
    assert!(audio.contains(&3000) && audio.contains(&-3000));
}
#[test]
fn mz_relocation_and_invalid_images() {
    let mut mz = vec![0; 32];
    mz[..2].copy_from_slice(b"MZ");
    mz[2] = 44;
    mz[4] = 1;
    mz[6] = 1;
    mz[8] = 2;
    mz[16] = 254;
    mz[17] = 255;
    mz[24] = 28;
    mz[28] = 1;
    mz.extend([
        0xb8, 0x31, 0, 0x3d, 0x41, 0x10, 0x75, 2, 0xcd, 0x20, 0xeb, 0xfe,
    ]);
    let mut m = Machine::from_bytes("TEST.EXE", mz.clone()).unwrap();
    m.run_frame(&mut vec![]);
    assert!(m.exited);
    mz.truncate(35);
    assert!(Machine::from_bytes("TEST.EXE", mz).is_err());
}
#[test]
fn dos_mouse_and_wait() {
    let mut m = run(&[
        0xb4, 0, 0xcd, 0x16, 0xb8, 3, 0, 0xcd, 0x33, 0x89, 0xda, 0x80, 0xc2, 48, 0xb4, 2, 0xcd,
        0x21, 0xcd, 0x20,
    ]);
    m.pointer(0.1, 0.5, 1);
    m.key(28, 13, true);
    m.run_frame(&mut vec![]);
    assert!(m.text().starts_with('1'));
}
#[test]
fn zip_reads_guest_data_without_host_execution() {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!("aruanbox-{}.zip", std::process::id()));
    let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let opt = zip::write::SimpleFileOptions::default();
    z.start_file("sub/game.com", opt).unwrap();
    let mut code = vec![
        0xba, 0x1a, 1, 0xb8, 0, 0x3d, 0xcd, 0x21, 0x93, 0xb9, 1, 0, 0xb4, 0x3f, 0xcd, 0x21, 0x8a,
        0x16, 0x1a, 1, 0xb4, 2, 0xcd, 0x21, 0xcd, 0x20,
    ];
    code.extend(b"data.bin\0");
    z.write_all(&code).unwrap();
    z.start_file("sub/DATA.BIN", opt).unwrap();
    z.write_all(b"Z").unwrap();
    z.start_file("sub/setup.exe", opt).unwrap();
    z.write_all(&[0; 100]).unwrap();
    z.finish().unwrap();
    assert!(Machine::candidate(&path));
    let mut m = Machine::load(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    m.run_frame(&mut vec![]);
    assert!(m.text().starts_with('Z'), "{}", m.debug_report());
}
#[test]
#[ignore = "set ARUANBOX_GAME to an Arcade Volleyball ZIP"]
fn volleyball_replay() {
    let path = std::env::var("ARUANBOX_GAME").unwrap();
    let mut m = Machine::load(std::path::Path::new(&path)).unwrap();
    let mut audio = vec![];
    for _ in 0..120 {
        m.run_frame(&mut audio)
    }
    let state = m.save_state();
    let play = |m: &mut Machine, press: bool| {
        if press {
            m.key(28, 13, true);
            m.key(57, 32, true);
            m.key(75, 0, true)
        }
        for _ in 0..100 {
            m.run_frame(&mut vec![])
        }
        assert!(m.fault.is_none() && !m.exited, "{}", m.debug_report());
        let mut px = vec![];
        m.render(&mut px);
        px
    };
    let driven = play(&mut m, true);
    m.load_state(&state).unwrap();
    assert_eq!(play(&mut m, true), driven);
    m.load_state(&state).unwrap();
    assert!(
        play(&mut m, false) != driven,
        "input did not affect the rendered frame"
    );
}

#[test]
fn batch_arguments_go_into_guest_psp() {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!("aruanbox-bat-{}.zip", std::process::id()));
    let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let opt = zip::write::SimpleFileOptions::default();
    z.start_file("GO.BAT", opt).unwrap();
    z.write_all(b"@echo off\r\nGame /run file.bas\r\n").unwrap();
    z.start_file("GAME.COM", opt).unwrap();
    z.write_all(&[0x8a, 0x16, 0x82, 0, 0xb4, 2, 0xcd, 0x21, 0xcd, 0x20])
        .unwrap();
    z.finish().unwrap();
    let mut m = Machine::load(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    m.run_frame(&mut vec![]);
    assert!(m.text().starts_with('/'));
}
