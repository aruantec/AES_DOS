use aruanbox::Machine;

/// Run a COM image for one frame and return the first line of text output.
fn output(code: &[u8]) -> String {
    let mut m = Machine::from_bytes("TEST.COM", code.to_vec()).unwrap();
    m.run_frame(&mut Vec::new());
    assert!(m.fault.is_none(), "{}", m.debug_report());
    m.text().trim().to_ascii_uppercase()
}

const PRINT_DL: [u8; 6] = [0xB4, 2, 0xCD, 0x21, 0xCD, 0x20];
fn with_print(mut code: Vec<u8>) -> Vec<u8> {
    code.extend(PRINT_DL);
    code
}

#[test]
fn bit_test_scan_and_bswap() {
    // 0F BA /4 BT AX,12 on 0x1000 sets carry -> SETC DL -> '1'.
    let bt = with_print(vec![
        0xB8, 0x00, 0x10, // MOV AX,1000h
        0x0F, 0xBA, 0xE0, 12, // BT AX,12
        0x0F, 0x92, 0xC2, // SETC DL
        0x80, 0xC2, b'0', // ADD DL,'0'
    ]);
    assert_eq!(output(&bt), "1");
    // BSWAP EAX and 0F BC/BD.
    let bswap = with_print(vec![
        0x66, 0xB8, 0x78, 0x56, 0x34, 0x12, // MOV EAX,12345678h
        0x0F, 0xC8, // BSWAP EAX -> AL=12h
        0x24, 0x0F, // AND AL,0Fh
        0x88, 0xC2, // MOV DL,AL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&bswap), "2");
    // BSF on 0x0018 -> 3
    let bsf = with_print(vec![
        0xB8, 0x18, 0x00, // MOV AX,18h
        0x0F, 0xBC, 0xD8, // BSF BX,AX
        0x88, 0xDA, // MOV DL,BL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&bsf), "3");
}

#[test]
fn segment_overrides_and_address_override_moffs() {
    // FS:[0300h] read through the 64 prefix; the word was written via DS.
    let fs = with_print(vec![
        0xB8, 0x00, 0x10, // MOV AX,1000h (PSP)
        0x8E, 0xE0, // MOV FS,AX
        0xC7, 0x06, 0x00, 0x03, b'A', 0x00, // MOV word [0300h],'A'
        0x64, 0xA0, 0x00, 0x03, // MOV AL,FS:[0300h]
        0x88, 0xC2, // MOV DL,AL
    ]);
    assert_eq!(output(&fs), "A");
    // 67-prefixed 32-bit moffs.
    let moffs = with_print(vec![
        0xC7, 0x06, 0x00, 0x03, b'B', 0x00, // MOV word [0300h],'B'
        0x67, 0xA0, 0x00, 0x03, 0x00, 0x00, // MOV AL,[dword 0300h]
        0x88, 0xC2,
    ]);
    assert_eq!(output(&moffs), "B");
    // PUSH FS / POP FS for POP FS.
    let push_pop = with_print(vec![
        0xB8, 0x00, 0x10, // MOV AX,1000h
        0x8E, 0xE0, // MOV FS,AX
        0xC7, 0x06, 0x00, 0x03, b'C', 0x00,
        0x0F, 0xA0, // PUSH FS
        0x31, 0xC0, // XOR AX,AX
        0x8E, 0xE0, // MOV FS,AX
        0x0F, 0xA1, // POP FS
        0x64, 0xA0, 0x00, 0x03, // MOV AL,FS:[0300h]
        0x88, 0xC2,
    ]);
    assert_eq!(output(&push_pop), "C");
}

#[test]
fn xadd_cmpxchg_and_wide_lea() {
    let xadd = with_print(vec![
        0xB8, 5, 0, // MOV AX,5
        0xBB, 3, 0, // MOV BX,3
        0x0F, 0xC1, 0xD8, // XADD AX,BX -> AX=8, BX=5
        0x88, 0xDA, // MOV DL,BL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&xadd), "5");
    let cmpxchg = with_print(vec![
        0xB0, 5, // MOV AL,5
        0xB9, 7, 0, // MOV CX,7
        0x0F, 0xB1, 0xC1, // CMPXCHG CX,AX -> mismatch, AL=CX=7
        0x88, 0xC2, // MOV DL,AL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&cmpxchg), "7");
    // 66 8D LEA EAX,[1234h]; print AL of 0x1234 & 0x0F.
    let lea = with_print(vec![
        0x66, 0x8D, 0x06, 0x34, 0x12, // LEA EAX,[1234h]
        0x24, 0x0F,
        0x88, 0xC2,
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&lea), "4");
    // 66 60/61 PUSHAD/POPAD preserve registers.
    let pushad = with_print(vec![
        0x66, 0xB8, 0x35, 0x12, 0x00, 0x00, // MOV EAX,1235h
        0x66, 0x60, // PUSHAD
        0x66, 0x31, 0xC0, // XOR EAX,EAX
        0x66, 0x61, // POPAD
        0x24, 0x0F,
        0x88, 0xC2,
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&pushad), "5");
}

#[test]
fn system_instructions_and_nops() {
    // SGDT writes a 6-byte descriptor; VERR sets ZF.
    let verr = with_print(vec![
        0x0F, 0x01, 0x06, 0x00, 0x03, // SGDT [0300h]
        0x0F, 0x00, 0xE0, // VERR AX -> ZF=1
        0x0F, 0x94, 0xC2, // SETZ DL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&verr), "1");
    // SMSW reports MP+ET with PE clear.
    let smsw = with_print(vec![
        0x0F, 0x01, 0xE0, // SMSW AX
        0x24, 0x0F,
        0x88, 0xC2,
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&smsw), "2");
    // MOV CR0 reads as zero.
    let cr = with_print(vec![
        0x0F, 0x20, 0xC0, // MOV EAX,CR0
        0x66, 0x85, 0xC0, // TEST EAX,EAX
        0x0F, 0x94, 0xC2, // SETZ DL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&cr), "1");
    // ARPL and ICEBP are consumed as no-ops.
    let nops = with_print(vec![
        0x63, 0xF0, // ARPL AX,SI
        0xF1, // ICEBP
        0xB2, b'K', // MOV DL,'K'
    ]);
    assert_eq!(output(&nops), "K");
}

#[test]
fn x87_arithmetic_compare_and_memory_formats() {
    // sqrt(1+1)=1.414 -> FISTP rounds to 1.
    let sqrt = with_print(vec![
        0xD9, 0xE8, // FLD1
        0xD9, 0xE8, // FLD1
        0xD8, 0xC1, // FADD ST(0),ST(1)
        0xD9, 0xFA, // FSQRT
        0xDF, 0x3E, 0x00, 0x02, // FISTP word [0200h]
        0xA0, 0x00, 0x02, // MOV AL,[0200h]
        0x04, b'0',
        0x88, 0xC2,
    ]);
    assert_eq!(output(&sqrt), "1");
    // FCOMP equal sets C3; FNSTSW AX + SAHF turns that into ZF.
    let equal = with_print(vec![
        0xD9, 0xE8, // FLD1
        0xD9, 0xE8, // FLD1
        0xD8, 0xD9, // FCOMP ST(1)
        0xDF, 0xE0, // FNSTSW AX
        0x9E, // SAHF
        0x74, 0x04, // JZ +4 (to MOV DL,'E')
        0xB2, b'N',
        0xEB, 0x02,
        0xB2, b'E',
    ]);
    assert_eq!(output(&equal), "E");
    // FILD word 5 + FLD1 + FADDP = 6.
    let fild = with_print(vec![
        0xC7, 0x06, 0x00, 0x02, 5, 0, // MOV word [0200h],5
        0xDF, 0x06, 0x00, 0x02, // FILD word [0200h]
        0xD9, 0xE8, // FLD1
        0xDE, 0xC1, // FADDP ST(1),ST(0)
        0xDF, 0x3E, 0x00, 0x02, // FISTP word [0200h]
        0xA0, 0x00, 0x02,
        0x04, b'0',
        0x88, 0xC2,
    ]);
    assert_eq!(output(&fild), "6");
    // 80-bit store/load roundtrip keeps 3.0.
    let tbyte = with_print(vec![
        0xD9, 0xE8, // FLD1
        0xD9, 0xE8,
        0xD8, 0xC1, // 2
        0xD9, 0xE8,
        0xD8, 0xC1, // 3
        0xDB, 0x3E, 0x00, 0x02, // FSTP tbyte [0200h]
        0xDB, 0x2E, 0x00, 0x02, // FLD tbyte [0200h]
        0xDF, 0x3E, 0x00, 0x03, // FISTP word [0300h]
        0xA0, 0x00, 0x03,
        0x04, b'0',
        0x88, 0xC2,
    ]);
    assert_eq!(output(&tbyte), "3");
    // FLD less-than compare: 0 < 1 sets CF after FNSTSW/SAHF.
    let less = with_print(vec![
        0xD9, 0xEE, // FLDZ
        0xD9, 0xE8, // FLD1 -> ST0=1, ST1=0
        0xD8, 0xD1, // FCOMP ST(1): 1 > 0 -> clears C0/C3
        0xDF, 0xE0, // FNSTSW AX
        0x9E, // SAHF (CF from C0=0)
        0x73, 0x04, // JNC +4 (to MOV DL,'G')
        0xB2, b'L',
        0xEB, 0x02,
        0xB2, b'G',
    ]);
    assert_eq!(output(&less), "G");
}

#[test]
fn wide_prefix_on_byte_forms_and_fixed_sizes() {
    // 66 on a byte-sized ADD is ignored (ADD AL,AL).
    let add = with_print(vec![
        0xB0, 3, // MOV AL,3
        0x66, 0x00, 0xC0, // ADD AL,AL (byte form keeps its size)
        0x04, b'0',
        0x88, 0xC2,
    ]);
    assert_eq!(output(&add), "6");
    // CMOVC AX,BX moves only when carry is set.
    let cmov = with_print(vec![
        0xB8, 3, 0, // MOV AX,3
        0xBB, 7, 0, // MOV BX,7
        0xF9, // STC
        0x0F, 0x42, 0xC3, // CMOVC AX,BX
        0x24, 0x0F,
        0x88, 0xC2,
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&cmov), "7");
}

#[test]
fn bound_raises_int5_only_out_of_range() {
    // Install an INT 5 handler at offset 0x11D (prints 'X'); the in-range
    // path prints 'O'. Bounds {0,10} live at 0200h.
    fn program(value: u8) -> Vec<u8> {
        let mut code = vec![
            0x31, 0xC0, // XOR AX,AX
            0x8E, 0xC0, // MOV ES,AX
            0x26, 0xC7, 0x06, 0x14, 0x00, 0x1D, 0x01, // MOV word ES:[0014h],011Dh
            0x26, 0xC7, 0x06, 0x16, 0x00, 0x00, 0x10, // MOV word ES:[0016h],1000h
            0xB8, value, 0x00, // MOV AX,value
            0x62, 0x06, 0x00, 0x02, // BOUND AX,[0200h]
            0xB2, b'O', // in range
            0xEB, 0x02, // JMP print
            0xB2, b'X', // INT 5 handler
            0xB4, 0x02, 0xCD, 0x21, 0xCD, 0x20, // print DL, exit
        ];
        assert_eq!(code.len(), 37);
        code.resize(0x100, 0);
        code.extend([0, 0, 10, 0]); // bounds at memory 0200h
        code
    }
    assert_eq!(output(&program(5)), "O");
    assert_eq!(output(&program(15)), "X");
}

#[test]
fn wide_pop_xchg_and_test() {
    let pop = with_print(vec![
        0x66, 0x68, 0x44, 0x33, 0x22, 0x11, // PUSH 11223344h
        0x66, 0x8F, 0x06, 0x00, 0x02, // POP dword [0200h]
        0xA0, 0x00, 0x02, // MOV AL,[0200h] -> 44h
        0x24, 0x0F,
        0x88, 0xC2,
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&pop), "4");
    let xchg = with_print(vec![
        0x66, 0xB8, 5, 0, 0, 0, // MOV EAX,5
        0x66, 0xBA, 7, 0, 0, 0, // MOV EDX,7
        0x66, 0x92, // XCHG EAX,EDX
        0x24, 0x0F,
        0x88, 0xC2,
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&xchg), "7");
    let test = with_print(vec![
        0x66, 0xB8, 0x05, 0x01, 0x00, 0x00, // MOV EAX,105h
        0x66, 0xA9, 0x00, 0x01, 0x00, 0x00, // TEST EAX,100h -> nonzero
        0x0F, 0x95, 0xC2, // SETNZ DL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&test), "1");
}

#[test]
fn x87_float64_store_is_a_double() {
    // DD /3 must store a double: 5 + 1 = 6 stored as qword and reloaded.
    let code = with_print(vec![
        0xC7, 0x06, 0x00, 0x02, 5, 0, // MOV word [0200h],5
        0xDF, 0x06, 0x00, 0x02, // FILD word [0200h]
        0xD9, 0xE8, // FLD1
        0xD8, 0xC1, // FADD ST(0),ST(1)
        0xDD, 0x1E, 0x00, 0x03, // FSTP qword [0300h]
        0xDD, 0x06, 0x00, 0x03, // FLD qword [0300h]
        0xDF, 0x3E, 0x00, 0x04, // FISTP word [0400h]
        0xA0, 0x00, 0x04, // MOV AL,[0400h]
        0x04, b'0',
        0x88, 0xC2,
    ]);
    assert_eq!(output(&code), "6");
}

#[test]
fn pit_ports_read_a_running_counter() {
    // Program PIT channel 2 with divisor 4000h, latch/read the low byte,
    // spin, latch/read again: the values must differ.
    let code = with_print(vec![
        0xB0, 0xB0, 0xE6, 0x43, // ch2, lo/hi access
        0xB0, 0x00, 0xE6, 0x42, // divisor low
        0xB0, 0x40, 0xE6, 0x42, // divisor high -> 4000h
        0xB0, 0x00, 0xE6, 0x43, // latch
        0xE4, 0x42, // IN AL,42h (low)
        0x88, 0xC3, // MOV BL,AL
        0xE4, 0x42, // IN AL,42h (high, discard)
        0xB9, 0x00, 0x40, 0x49, 0x75, 0xFD, // delay loop
        0xB0, 0x00, 0xE6, 0x43, // latch again
        0xE4, 0x42, // IN AL,42h
        0x38, 0xD8, // CMP AL,BL
        0x74, 0x06, // JZ same
        0xB2, b'N',
        0xEB, 0x02,
        0xB2, b'S',
    ]);
    assert_eq!(output(&code), "N");
}

#[test]
fn bios_break_and_disk_interrupts() {
    // INT 23h returns to the caller.
    let brk = with_print(vec![0xCD, 0x23, 0xB2, b'O']);
    assert_eq!(output(&brk), "O");
    // INT 25h fails with carry set and leaves the flags on the stack.
    let disk = with_print(vec![
        0xB0, 0, // MOV AL,0 (drive A)
        0xCD, 0x25, // INT 25h
        0x72, 0x04, // JC +4
        0xB2, b'N',
        0xEB, 0x02,
        0xB2, b'Y',
        0x9D, // POPF
    ]);
    assert_eq!(output(&disk), "Y");
    // INT 15h AH=88h reports no extended memory and clears carry.
    let ext = with_print(vec![
        0xB8, 0x00, 0x88, // MOV AX,8800h
        0xCD, 0x15, // INT 15h
        0x0F, 0x92, 0xC2, // SETC DL
        0x80, 0xC2, b'0',
    ]);
    assert_eq!(output(&ext), "0");
}

#[test]
fn dos_clock_uses_the_frame_clock() {
    // Wait for a key, then print hundredths/10 from INT 21h/2Ch.
    let code = with_print(vec![
        0xB4, 0x00, 0xCD, 0x16, // INT 16h wait
        0xB4, 0x2C, 0xCD, 0x21, // INT 21h get time
        0x88, 0xD0, // MOV AL,DL
        0xB4, 0x00, // MOV AH,0
        0xB1, 0x0A, // MOV CL,10
        0xF6, 0xF1, // DIV CL
        0x80, 0xC0, b'0',
        0x88, 0xC2, // MOV DL,AL
    ]);
    let mut m = Machine::from_bytes("CLOCK.COM", code).unwrap();
    for _ in 0..30 {
        m.run_frame(&mut Vec::new());
    }
    m.key(28, 13, true);
    m.run_frame(&mut Vec::new());
    assert!(m.fault.is_none(), "{}", m.debug_report());
    // 30 frames at 60 Hz = 50 hundredths -> '5'.
    assert!(m.text().starts_with('5'), "{}", m.debug_report());
}

#[test]
fn dos_dup_handle_reaches_the_console() {
    let code = vec![
        0xB8, 0x00, 0x45, // MOV AX,4500h (DUP)
        0xBB, 0x01, 0x00, // MOV BX,1 (stdout)
        0xCD, 0x21, // INT 21h -> AX = new handle
        0x89, 0xC3, // MOV BX,AX
        0xB9, 0x01, 0x00, // MOV CX,1
        0xBA, 0x16, 0x01, // MOV DX,0116h
        0xB4, 0x40, // MOV AH,40h
        0xCD, 0x21, // INT 21h
        0xCD, 0x20, // INT 20h
        b'D',
    ];
    let mut m = Machine::from_bytes("DUP.COM", code).unwrap();
    m.run_frame(&mut Vec::new());
    assert!(m.fault.is_none() && m.exited, "{}", m.debug_report());
    assert!(m.text().starts_with('D'), "{}", m.debug_report());
}

#[test]
fn fpu_state_survives_save_and_restore() {
    let code = with_print(vec![
        0xD9, 0xE8, // FLD1
        0xB4, 0x00, 0xCD, 0x16, // INT 16h wait
        0xD9, 0xE8, // FLD1
        0xD8, 0xC1, // FADD ST(0),ST(1) -> 2
        0xDF, 0x3E, 0x00, 0x02, // FISTP word [0200h]
        0xA0, 0x00, 0x02, // MOV AL,[0200h]
        0x04, b'0',
        0x88, 0xC2,
    ]);
    let mut m = Machine::from_bytes("FPU.COM", code).unwrap();
    m.run_frame(&mut Vec::new());
    let saved = m.save_state();
    let play = |m: &mut Machine| {
        m.key(28, 13, true);
        m.run_frame(&mut Vec::new());
        assert!(m.fault.is_none(), "{}", m.debug_report());
        m.text()
    };
    let first = play(&mut m);
    m.load_state(&saved).unwrap();
    let second = play(&mut m);
    assert!(first.starts_with('2'), "{first}");
    assert_eq!(first, second);
    assert!(m.load_state(&saved[..saved.len() / 2]).is_err());
}
