# AruanBox

AruanBox is an experimental DOS PC emulator in Rust for AES Oxide. The
sibling checkout directory is **AruanDOS** and the Cargo package is
**aruanbox**. Its intended upstream is [AES_DOS](https://github.com/aruantec/AES_DOS).

The CPU interpreter, devices, executable loader and operating system services
are original Rust implementations. There is no external emulator, DOS
installation, BIOS ROM, host shell or native execution of guest programs.
Dependencies supply ZIP decompression, CRC, bitmap glyphs and serialization.

## Running

AES automatically selects AruanBox for DOS. Add a ZIP containing the game
and its data files, or a self-contained COM or EXE. The loader looks for
a direct command in a common startup batch file or a BASICA, GWBASIC or QBASIC /RUN launcher, supplies the PSP command
tail and otherwise ranks executable names. It does not interpret arbitrary
batch logic. A loose executable sees only itself. Guest writes live in
the virtual drive and persist through save states. The original archive
is read-only.

AES presents the framebuffer through its normal 4:3 scaling and filter
pipeline. Use the keyboard or gamepad. D-pad directions map to arrow keys,
Start to Enter, Select to Escape, and the face buttons to Space, Ctrl,
Alt and Shift. AES reserves some keyboard shortcuts. Shifted symbols use a US keyboard layout. Ctrl+letter combinations supply
control characters except for the reset shortcut. The mouse interface
supports position and button polling.

| Shortcut | Operation |
|---|---|
| F5 | Save a state including the virtual drive and a screenshot |
| F6 | Cycle slots 1 through 9 |
| F7 | Load the current slot |
| F9 | Write frame.png, report.txt and core.state under the system temp directory in aes_dos_dumps |
| Ctrl+R | Reload the original media |

Snapshots can contain original game files. Keep them private. AES writes
slots next to the game, e.g. GAME.ZIP.state1. Only load trusted states.
State compatibility is experimental.

## Coverage

* 20-bit segmented memory, 8086 integer execution, selected 186 and 386
  real-mode instructions (including dword shifts, rotates, bit operations,
  multiply/divide and sign/zero extension), software interrupts and saved
  BIOS vectors invoked through alternate interrupt numbers.
* COM and relocated MZ images, DOS file handles, seeking, memory blocks,
  simple find-first/next, BIOS keyboard and video calls, clock ticks.
* Text, CGA, partial planar EGA/VGA, packed VGA mode 13h, DAC writes,
  PIT channel 0 music timing and channel 2 PC speaker.
* 48 kHz stereo output mixing the speaker, approximate nine-channel
  AdLib melodic FM and Sound Blaster 2.0 unsigned 8-bit mono playback.
  The guest environment sets `BLASTER=A220 I5 D1 T3`. If a game asks for
  settings, select AdLib for music and Sound Blaster at 220h, IRQ 5,
  DMA 1 for effects. No host configuration files are modified.
  State format 2 includes the audio hardware and reads version 1 saves.
  Dump reports include a three-bit source mask (PCM, FM, speaker).
* The host calls `Machine::run_frame` at 60 Hz. A fixed instruction
  budget bounds guest work per frame. Use `Machine::dimensions` and
  `Machine::render` for packed 0xRRGGBB pixels.

This is a first real-mode implementation. Protected mode, DPMI,
DOS extenders, x87 arithmetic, full VGA register semantics, 16-bit or ADPCM sound,
OPL percussion mode, MIDI, disk images and CD-ROMs are unsupported. Timing is approximate.
A child EXEC can replace the active program, without a return to the
parent. BIOS fonts, code pages, mouse and keyboard handling are partial.
ZIPs have a 64 MiB uncompressed budget and an 8192-entry limit.
An unsupported instruction can stop a session with a diagnostic.
A rendered menu alone does not establish playability.

## Development

Run `cargo test --release` for the self-contained tests. Set
`ARUANBOX_GAME` to a local Arcade Volleyball ZIP and run
`cargo test --release --test real_mode -- --include-ignored` for a
frame comparison across input and state restore. Set `ARUANBOX_BASIC` to an
Aardvark Attack ZIP and run `cargo test --release --test compatibility -- --include-ignored`
to check the BASIC launcher and input replay.

Set `ARUANBOX_FM` to the Air Bucks v1.2 simulation ZIP and `ARUANBOX_PCM`
to the German Andromedas Erbe Teil 1 (1994) ZIP for the optional audio
replay checks in `cargo test --release --test audio -- --include-ignored`.
The probe counts frames containing nonzero output, including device tests.
This does not prove that a soundtrack or effects are reproduced correctly.

The headless probe reads one absolute game path per line on stdin.
`cargo run --release --example probe -- 125` runs each entry for
up to 125 frames with Enter at frames 60 and 120. To capture final
PPM frames set `ARUANBOX_PREVIEW` to an existing output directory.

## Public references

* [Intel 8086 and 8088 documentation](https://www.pcjs.org/documents/manuals/intel/8086/)
* [x86 instruction reference](https://www.felixcloutier.com/x86/)
* [MZ executable layout](https://wiki.osdev.org/MZ)
* [Ralf Brown's DOS kernel interrupt list](https://fd.lod.bz/rbil/interrup/dos_kernel/index.html)
* [Mouse position and buttons](https://fd.lod.bz/rbil/interrup/io_mouse/330003.html)
* [VGA hardware](https://wiki.osdev.org/VGA_Hardware)

* [Creative Sound Blaster programming guide](https://www.scs.stanford.edu/05au-cs240c/lab/hardware/SoundBlaster.pdf)
* [ISA DMA channels](https://wiki.osdev.org/ISA_DMA)
* [AdLib registers](https://moddingwiki.shikadi.net/wiki/OPL_chip)
* [PC programmable interval timer](https://wiki.osdev.org/Programmable_Interval_Timer)
