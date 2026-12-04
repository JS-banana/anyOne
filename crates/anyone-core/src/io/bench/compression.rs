use super::{PI, cpu, footprint};
use crate::vt::{AnyoneFrame, AnyoneRenderResult, Atlas, Terminal, pointer::Scroll};
use std::{
    fmt::Write,
    mem::MaybeUninit,
    time::{Duration, Instant},
};

fn replay(term: &mut Terminal, stream: &[u8], repeats: usize) {
    for _ in 0..repeats {
        for chunk in stream.chunks(64 * 1024) {
            term.write(chunk);
            std::hint::black_box(term.drain());
        }
    }
}

fn write_rates(term: &mut Terminal, stream: &[u8]) -> (f64, f64) {
    // Report the first MB separately: enough new output can evict all of the
    // compressed pages, masking a cost during the initial writes.
    let first = 1_000_000usize.div_ceil(stream.len());
    let total = 24_000_000usize.div_ceil(stream.len());
    let start = Instant::now();
    replay(term, stream, first);
    let early = start.elapsed();
    replay(term, stream, total - first);
    let mbps =
        |repeats, elapsed: Duration| (repeats * stream.len()) as f64 / 1e6 / elapsed.as_secs_f64();
    (mbps(first, early), mbps(total, start.elapsed()))
}

fn scroll_to_top(term: &mut Terminal, history: u64) -> Duration {
    let start = Instant::now();
    let (_, moved) = term.scroll(
        Scroll {
            lines: history as f64,
            x_px: 0.0,
            y_px: 0.0,
            modifiers: 0,
        },
        false,
    );
    let elapsed = start.elapsed();
    assert!(moved);
    elapsed
}

#[test]
fn compression_preserves_viewport_scroll_position_and_selection_text() {
    let mut term = Terminal::new(200, 50).unwrap();
    if !term.memory_usage().compression_supported {
        return;
    }
    let mut lines = String::new();
    for n in 0..5000 {
        write!(lines, "history line {n:04}\r\n").unwrap();
    }
    term.write(lines.as_bytes());
    let (_, moved) = term.scroll(
        Scroll {
            lines: (term.history_rows() / 2) as f64,
            x_px: 0.0,
            y_px: 0.0,
            modifiers: 0,
        },
        false,
    );
    assert!(moved && term.select_all());
    let offset = term.viewport_offset();
    let viewport = term.screen_text().unwrap();
    let selection = term.selection_text().unwrap();
    assert!(offset > 0 && offset < term.history_rows());
    assert!(viewport.contains("history line "));
    assert!(selection.contains("history line 4999"));

    let complete = (0..100).any(|_| !term.compress_scrollback_step());
    assert!(complete && term.memory_usage().primary.compressed_pages > 0);
    assert_eq!(term.viewport_offset(), offset);
    assert_eq!(term.screen_text().unwrap(), viewport);
    assert_eq!(term.selection_text().unwrap(), selection);
    assert_eq!(term.viewport_offset(), offset);
}

#[test]
#[ignore = "release incremental compression benchmark; no PTY or CLI needed"]
fn bench_scrollback_compression() {
    let mut log = String::new();
    for i in 0..160 {
        writeln!(log, "2026-12-01T12:{:02}:{:02}Z INFO worker request={i:05} method=GET path=/health status=200 duration={}ms\r", i / 60, i % 60, i % 19 + 1).unwrap();
    }
    for (name, stream) in [("pi1 fixture", PI), ("plain log", log.as_bytes())] {
        let mut term = Terminal::new(200, 50).unwrap();
        let supported = term.memory_usage().compression_supported;
        println!(
            "{name}: compression_supported={supported} on {}",
            std::env::consts::OS
        );
        if !supported {
            return;
        }
        replay(&mut term, stream, 32_000_000usize.div_ceil(stream.len()));
        let (early_before, rate_before) = write_rates(&mut term, stream);
        let history = term.history_rows();
        assert!(history > 0);

        let mut atlas = Atlas::default();
        atlas.reset(128, 128);
        let mut cells = vec![MaybeUninit::uninit(); 200 * 50];
        let mut out = AnyoneFrame::default();
        let mut frame = |term: &mut Terminal| {
            let start = Instant::now();
            let result = term.render_frame(&mut atlas, &mut cells, &mut out);
            let elapsed = start.elapsed();
            assert_eq!(result, AnyoneRenderResult::AnyoneDrawn);
            elapsed
        };
        let us = |d: Duration| d.as_secs_f64() * 1e6;
        // Warm the renderer and atlas. Both timed top frames start at the
        // bottom and both use a warm atlas, so compare core frame costs.
        frame(&mut term);
        scroll_to_top(&mut term, history);
        frame(&mut term);
        assert!(term.reset_input_view());
        frame(&mut term);
        let plain_scroll = scroll_to_top(&mut term, history);
        let plain_frame = frame(&mut term);
        assert!(term.reset_input_view());
        frame(&mut term);

        let snapshot = |stage: &str, term: &Terminal| {
            let mb = footprint();
            let usage = term.memory_usage();
            println!("{name} {stage}: phys_footprint={mb:.3} MB; {usage:?}");
            (usage, mb)
        };
        let (before, footprint_before) = snapshot("before", &term);
        assert!((9_600_000..=10_400_000).contains(&before.primary.resident_bytes));
        assert_eq!(before.primary.compressed_pages, 0);
        let mut steps = 0;
        let mut longest = Duration::ZERO;
        let cpu_before = cpu();
        let start = Instant::now();
        loop {
            let step_start = Instant::now();
            let pending = term.compress_scrollback_step();
            longest = longest.max(step_start.elapsed());
            steps += 1;
            if !pending {
                break;
            }
            assert!(steps < 10_000, "compression did not reach COMPLETE");
        }
        let wall = start.elapsed();
        let cpu_ms = (cpu() - cpu_before) * 1e3;
        let (after, footprint_after) = snapshot("after COMPLETE", &term);
        assert_eq!(term.history_rows(), history);
        let remaining = after.primary.resident_bytes as f64 / before.primary.resident_bytes as f64;
        println!(
            "{name}: {history} history lines; primary resident={:.2}% of original ({:.2}% saved); footprint saved={:.3} MB; steps={steps}; CPU={cpu_ms:.3} ms (RUSAGE_SELF); wall={:.3} ms; max step={:.1} us",
            100.0 * remaining,
            100.0 * (1.0 - remaining),
            footprint_before - footprint_after,
            wall.as_secs_f64() * 1e3,
            us(longest)
        );

        let compressed_scroll = scroll_to_top(&mut term, history);
        snapshot("at top, before frame", &term);
        let compressed_frame = frame(&mut term);
        snapshot("at top, after frame", &term);
        println!(
            "{name} top viewport: scroll {:.1} -> {:.1} us; frame {:.1} -> {:.1} us (uncompressed -> compressed)",
            us(plain_scroll),
            us(compressed_scroll),
            us(plain_frame),
            us(compressed_frame)
        );

        assert!(term.reset_input_view());
        snapshot("before resuming writes", &term);
        let activity_before = term.compression_activity();
        let (early_after, rate_after) = write_rates(&mut term, stream);
        let changed = term.compression_activity() != activity_before;
        snapshot("after resuming writes", &term);
        println!(
            "{name} resumed: activity_changed={changed}; first ~1 MB {early_before:.2} -> {early_after:.2} MB/s; total ~24 MB {rate_before:.2} -> {rate_after:.2} MB/s (uncompressed -> compressed)"
        );
    }
}
