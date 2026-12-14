use super::*;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::time::Instant;

const FIXTURES: [(&str, &[u8]); 5] = [
    (
        "claude2",
        include_bytes!("../../tests/fixtures/claude2.pty.bin"),
    ),
    (
        "claude4",
        include_bytes!("../../tests/fixtures/claude4.pty.bin"),
    ),
    (
        "codex2",
        include_bytes!("../../tests/fixtures/codex2.pty.bin"),
    ),
    ("agy2", include_bytes!("../../tests/fixtures/agy2.pty.bin")),
    ("pi1", include_bytes!("../../tests/fixtures/pi1.pty.bin")),
];
const PROBE: &[u8] = b"\x1b]7501;?";
const RESPONSE: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth";

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Report {
    state: String,
    kind: String,
    app: String,
    msg: String,
}

#[derive(Deserialize)]
struct Expected {
    bytes: usize,
    probes: usize,
    reports: Vec<Report>,
    title_changes: usize,
    last_title: String,
}

#[test]
fn feeds_and_reads_a_cell() {
    assert!(Terminal::new(0, 1).is_none());
    let mut terminal = Terminal::new(10, 2).unwrap();
    terminal.write("中x  \r\ne\u{301}".as_bytes());
    assert_eq!(terminal.cell(0, 0), Some('中'));
    assert_eq!(terminal.cell(2, 0), Some('x'));
    assert_eq!(terminal.cell(10, 0), None);
    assert_eq!(terminal.screen_text().unwrap(), "中x\ne\u{301}");
}

#[test]
fn exit_presentation_uses_the_primary_grid_and_preserves_scrollback() {
    let mut t = Terminal::new(12, 3).unwrap();
    assert!(t.exit_screen_empty());
    t.write(b"    \x1b[41m \x1b[0m\x1b[?1049hworking");
    assert!(t.alternate_screen());
    assert!(t.exit_screen_empty());
    assert!(!t.alternate_screen());
    t.write("结果".as_bytes());
    t.write(b"\x1b[?1049hworking\x1b[?10");
    assert!(!t.exit_screen_empty());
    assert!(t.screen_text().unwrap().contains("结果"));
    t.write(b"\r\n\r\n\r\n\x1b[2J");
    assert!(t.history_rows() > 0);
    assert!(!t.exit_screen_empty());
    t.write(b"\x1b[3J\x1b[2J");
    assert!(t.exit_screen_empty());
    t.write(b"\x1b[3;12HX");
    assert!(!t.exit_screen_empty());
}

#[test]
fn fixtures_match_recording_under_random_and_single_byte_chunks() {
    let expected: BTreeMap<String, Expected> =
        serde_json::from_str(include_str!("../../tests/fixtures/expect.json")).unwrap();
    let mut seed = 0x41c6_ce57u32;
    for (name, bytes) in FIXTURES {
        let e = &expected[name];
        assert_eq!(bytes.len(), e.bytes);
        let probes: Vec<_> = bytes
            .windows(PROBE.len() + 1)
            .filter(|win| win.starts_with(PROBE))
            .map(|win| terminator(win[PROBE.len()]))
            .collect();
        assert_eq!(probes.len(), e.probes);
        for single_byte in [false, true] {
            let mut vt = Terminal::new(120, 40).unwrap();
            vt.receiver().trace = true;
            let (mut start, mut title) = (0, String::new());
            let mut replies = Vec::new();
            while start < bytes.len() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let len = if single_byte {
                    1
                } else {
                    (seed >> 16) as usize + 1
                };
                let end = (start + len).min(bytes.len());
                vt.write(&bytes[start..end]);
                let effects = vt.drain();
                assert!(!effects.callback_panicked);
                if let Some(new) = effects.title {
                    title = new;
                }
                replies.extend(
                    effects
                        .replies
                        .into_iter()
                        .filter(|reply| reply.starts_with(PROBE)),
                );
                start = end;
            }
            assert_eq!(
                replies,
                probes
                    .iter()
                    .map(|ending| [RESPONSE, ending].concat())
                    .collect::<Vec<_>>(),
                "{name}"
            );
            let receiver = vt.receiver();
            let reports: Vec<_> = receiver
                .reports
                .iter()
                .map(|r| Report {
                    state: ["idle", "working", "done", "blocked", "error", "clear"]
                        [r.state as usize]
                        .into(),
                    kind: ["", "permission", "question", "auth"][r.kind as usize].into(),
                    app: r.app.clone(),
                    msg: r.message.clone(),
                })
                .collect();
            assert_eq!(reports, e.reports, "{name}");
            assert_eq!(receiver.title_changes, e.title_changes, "{name}");
            assert_eq!(title, e.last_title, "{name}");
        }
        println!(
            "{name}: {} reports, {} title changes, {} probes",
            e.reports.len(),
            e.title_changes,
            e.probes
        );
    }
}

fn terminator(first: u8) -> &'static [u8] {
    match first {
        7 => b"\x07",
        27 => b"\x1b\\",
        _ => panic!("unexpected OSC terminator: {first}"),
    }
}

#[test]
fn queries_sizes_and_sanitizes_effects() {
    let mut vt = Terminal::new(90, 32).unwrap();
    assert!(vt.resize(90, 32, 11, 19));
    let query = |vt: &mut Terminal, bytes: &[u8]| {
        vt.write(bytes);
        vt.drain().replies.concat()
    };
    assert_eq!(
        query(&mut vt, b"\x1b]7501;?\x07\x1b]7501;?\x1b\\"),
        [RESPONSE, b"\x07", RESPONSE, b"\x1b\\"].concat()
    );
    assert_eq!(
        query(&mut vt, b"\x1b[>q"),
        concat!("\x1bP>|anyOne ", env!("ANYONE_VERSION"), "\x1b\\").as_bytes()
    );
    assert_eq!(
        query(&mut vt, b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\"),
        b"\x1b]10;rgb:cdcd/d3d3/dede\x1b\\\x1b]11;rgb:1b1b/1d1d/2b2b\x1b\\"
    );
    assert_eq!(
        query(&mut vt, b"\x1b[14t\x1b[16t\x1b[18t"),
        b"\x1b[4;608;990t\x1b[6;19;11t\x1b[8;32;90t"
    );
    assert_eq!(query(&mut vt, b"\x1b[c\x1b[6n"), b"\x1b[?62;22c\x1b[1;1R");
    let kitty = query(&mut vt, b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    assert!(!kitty.windows(2).any(|pair| pair == b"OK"));
    assert!(query(&mut vt, b"\x1b]52;c;?\x07\x1b[21t").is_empty());

    vt.write(concat!(
        "\x1b]2;Ti\u{202e}tle\u{0085}\u{2068}\x07",
        "\x1b]7501;state=blocked:kind=permission:app=test:progress=23:msg=YmVmb3Jl4oCuYWZ0ZXLigI/igac=\x07",
        "\x1b]7501;state=done:id=child\x07",
        "\x1b]777;notify;\u{200e}title;bo\u{0085}dy\x07",
        "\x1b]52;c;SGVsbG8=\x07\x07\x07\x1b[?2026h"
    ).as_bytes());
    let effects = vt.drain();
    assert_eq!(effects.title.as_deref(), Some("Title"));
    let status = effects.status.unwrap().unwrap();
    assert_eq!((status.state, status.kind, status.progress), (3, 1, 23));
    assert_eq!(status.message, "beforeafter");
    assert_eq!(effects.ignored_status, 1);
    assert_eq!(
        effects.notifications.last().map(|(_, note)| note.clone()),
        Some(Notification {
            title: "title".into(),
            body: "body".into()
        })
    );
    assert_eq!(effects.clipboard.as_deref(), Some("Hello"));
    assert_eq!(effects.bells, 2);
    assert!(effects.held_since.is_some() && !effects.hold_ended);
    assert!(vt.drain().clipboard.is_none());
    vt.write(b"\x1b[?2026l\x1b]7501;state=clear\x07");
    let effects = vt.drain();
    assert!(effects.held_since.is_none() && effects.hold_ended);
    assert_eq!(effects.status, Some(None));
}

#[test]
fn scrollback_respects_byte_and_line_limits() {
    fn fill(cols: u16) -> Terminal {
        let mut terminal = Terminal::new(cols, 50).unwrap();
        let mut line = vec![b'x'; usize::from(cols) - 1];
        line.extend_from_slice(b"\r\n");
        let chunk = line.repeat(256);
        for _ in 0..512 {
            terminal.write(&chunk);
        }
        terminal
    }

    // Pruning operates on whole pages (about 400 KB per terminal.h).
    let wide = fill(200); // 26 MB of input, not counting retained grid metadata.
    let resident = wide.memory_usage().primary.resident_bytes;
    assert!(
        (9_600_000..=10_400_000).contains(&resident),
        "{resident} bytes"
    );
    assert!(wide.history_rows() < 9_500, "the byte limit should win");

    let narrow = fill(80);
    let rows = narrow.history_rows();
    assert!((9_500..=10_000).contains(&rows), "{rows} lines");
    let resident = narrow.memory_usage().primary.resident_bytes;
    assert!(
        resident < 9_600_000,
        "the line limit should win: {resident} bytes"
    );
}

#[test]
#[ignore = "release throughput benchmark"]
fn bench_vt() {
    fn measure(bytes: &[u8]) -> f64 {
        let mut terminal = Terminal::new(200, 50).unwrap();
        let start = Instant::now();
        for chunk in bytes.chunks(64 * 1024) {
            terminal.write(chunk);
            std::hint::black_box(terminal.drain());
        }
        bytes.len() as f64 / 1_000_000.0 / start.elapsed().as_secs_f64()
    }
    fn sample(name: &str, stream: &[u8], minimum: usize) {
        let bytes = stream.repeat(minimum.div_ceil(stream.len()));
        let values: [f64; 5] = std::array::from_fn(|_| measure(&bytes));
        let mut ordered = values;
        ordered.sort_by(f64::total_cmp);
        println!(
            "7a {name}: {} bytes; MB/s samples={values:.2?}, min={:.2}, median={:.2}",
            bytes.len(),
            ordered[0],
            ordered[2]
        );
        if name == "mixed" {
            assert!(ordered[0] >= 150.0, "mixed VT throughput below 150 MB/s");
        }
    }
    for (name, stream) in FIXTURES {
        sample(name, stream, 20_000_000);
    }
    let mixed = FIXTURES.map(|(_, data)| data).concat();
    sample("mixed", &mixed, 100_000_000);
}

#[test]
fn terminal_notifications_keep_the_first_batch_in_feed_order() {
    let mut terminal = Terminal::new(80, 24).unwrap();
    let sequences = (0..super::NOTIFICATION_BATCH_LIMIT + 3)
        .map(|index| format!("\x1b]777;notify;Title;{index}\x07"))
        .collect::<String>();
    terminal.write(sequences.as_bytes());
    let notes = terminal.drain().notifications;
    assert_eq!(notes.len(), super::NOTIFICATION_BATCH_LIMIT);
    for (index, (at, note)) in notes.iter().enumerate() {
        assert_eq!(note.body, index.to_string());
        assert!(*at >= notes[0].0);
    }
}
