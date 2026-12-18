//! Run one or more local games headlessly. No guest files are written.
use aruanbox::Machine;
use std::io::BufRead;
fn main() {
    let frames = std::env::args()
        .nth(1)
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    for path in std::io::stdin().lock().lines().map_while(Result::ok) {
        let mut m = match Machine::load(std::path::Path::new(&path)) {
            Ok(m) => m,
            Err(e) => {
                println!("{path}\t{e}");
                continue;
            }
        };
        let mut audio = Vec::new();
        let mut px = Vec::new();
        let mut changes = 0;
        let mut sound_frames = 0;
        let mut peak = 0u16;
        let mut prev = Vec::new();
        for i in 0..frames {
            if i == 60 || i == 120 || i == 180 {
                m.key(28, 13, true);
                m.key(28, 13, false)
            }
            m.run_frame(&mut audio);
            if let Some(level) = audio.iter().map(|v| v.unsigned_abs()).max() {
                peak = peak.max(level);
                if level > 0 { sound_frames += 1; }
            }
            if i % 15 == 0 || m.fault.is_some() || m.exited {
                m.render(&mut px);
                if px != prev {
                    changes += 1;
                    prev.clone_from(&px)
                }
            }
            if m.fault.is_some() || m.exited {
                break;
            }
        }
        m.render(&mut px);
        if let Ok(dir) = std::env::var("ARUANBOX_PREVIEW") {
            let (w, h) = m.dimensions();
            let mut bytes = format!("P6\n{w} {h}\n255\n").into_bytes();
            for c in &px {
                bytes.extend(&c.to_be_bytes()[1..])
            }
            std::fs::write(
                format!("{dir}/{:08x}.ppm", crc32fast::hash(path.as_bytes())),
                bytes,
            )
            .unwrap()
        }
        println!(
            "{path}\t{changes} changes\t{} pixels\taudio {sound_frames} frames peak {peak}\t{}",
            px.iter().filter(|&&c| c != 0).count(),
            m.debug_report()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}
