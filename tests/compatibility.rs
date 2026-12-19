use aruanbox::Machine;

fn execute(code: &[u8]) -> Machine {
    let mut m = Machine::from_bytes("TEST.COM", code.to_vec()).unwrap();
    m.run_frame(&mut Vec::new());
    m
}

#[test]
fn remapped_keyboard_and_video_bios() {
    // Install copies of the original INT 09 and INT 10 vectors under EF and EE.
    let m = execute(&[
        0x31, 0xc0, 0x8e, 0xc0, // ES = 0
        0x26, 0xc7, 0x06, 0xbc, 3, 9, 0, 0x26, 0xc7, 0x06, 0xbe, 3, 0, 0xf0, 0x26, 0xc7, 0x06,
        0xb8, 3, 16, 0, 0x26, 0xc7, 0x06, 0xba, 3, 0, 0xf0, 0xcd, 0xef, 0xb8, b'K', 14, 0xcd, 0xee,
        0xcd, 0x20,
    ]);
    assert!(
        m.exited && m.text().starts_with('K'),
        "{}",
        m.debug_report()
    );
    // An unclaimed vector points at the IRET stub, so the call returns to
    // the next instruction instead of stopping the program.
    let after = execute(&[0xcd, 0xef, 0xb8, b'X', 14, 0xcd, 0x10, 0xcd, 0x20]);
    assert!(
        after.exited && after.fault.is_none() && after.text().starts_with('X'),
        "{}",
        after.debug_report()
    );
}

#[test]
fn shift_extend_and_divide() {
    let m = execute(&[
        0x66, 0xb8, 0, 0, 0x81, 0, // EAX = 129 << 16
        0x66, 0xc1, 0xe8, 16, // SHR EAX,16
        0x66, 0x0f, 0xb6, 0xc0, // MOVZX EAX,AL
        0x66, 0x99, // CDQ
        0x66, 0xb9, 2, 0, 0, 0, 0x66, 0xf7, 0xf9, // IDIV ECX = 64 remainder 1
        0x66, 0xff, 0xc0, // INC EAX
        0x66, 0xff, 0xf0, 0x66, 0x5b, 0x88, 0xd8, 0xb4, 14, 0xcd, 16, 0xcd, 0x20,
    ]);
    assert!(
        m.exited && m.text().starts_with('A'),
        "{}",
        m.debug_report()
    );
    let overflow = execute(&[
        0x66, 0xba, 0, 0, 0, 128, 0x66, 0x31, 0xc0, 0x66, 0xb9, 255, 255, 255, 255, 0x66, 0xf7,
        0xf9,
    ]);
    assert_eq!(overflow.fault.as_deref(), Some("Division overflow"));
}

#[test]
fn double_shifts_and_zero_count_carry() {
    let m = execute(&[
        0xb8, 4, 0, 0xbb, 0, 16, 0xb1, 4, 0x0f, 0xa5, 0xd8, // SHLD AX,BX,CL = 0x41
        0x66, 0x0f, 0xb7, 0xc0, 0x66, 0x0f, 0xac, 0xd8, 1, // SHRD EAX,EBX,1 sets carry
        0x66, 0xc1, 0xe8, 32, // masked zero preserves carry
        0x66, 0xd1, 0xd0, // RCL EAX,1
        0xb4, 14, 0xcd, 16, 0xcd, 0x20,
    ]);
    assert!(
        m.exited && m.text().starts_with('A'),
        "{}",
        m.debug_report()
    );
}

#[test]
#[ignore = "ARUANBOX_BASIC points to the local Aardvark Attack ZIP"]
fn basic_launcher_and_keyboard_replay() {
    let path = std::env::var("ARUANBOX_BASIC").unwrap();
    let mut m = Machine::load(std::path::Path::new(&path)).unwrap();
    let mut audio = Vec::new();
    for _ in 0..125 {
        m.run_frame(&mut audio);
    }
    assert!(
        m.text().to_uppercase().contains("AARDVARK ATTACK"),
        "{}",
        m.debug_report()
    );
    let saved = m.save_state();
    let mut replay = |m: &mut Machine, answer| {
        m.load_state(&saved).unwrap();
        if answer {
            m.key(21, b'y', true);
            m.key(21, b'y', false);
            m.key(28, 13, true);
            m.key(28, 13, false);
        }
        for _ in 0..90 {
            m.run_frame(&mut audio);
        }
        assert!(!m.exited && m.fault.is_none(), "{}", m.debug_report());
        let mut pixels = vec![];
        m.render(&mut pixels);
        assert!(pixels.iter().any(|&v| v != 0));
        pixels
    };
    let instructions = replay(&mut m, true);
    assert!(instructions == replay(&mut m, true));
    assert!(
        instructions != replay(&mut m, false),
        "keyboard input had no effect"
    );
}
