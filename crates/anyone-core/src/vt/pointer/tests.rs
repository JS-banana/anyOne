use super::*;
use crate::ffi::*;

fn event(
    action: u32,
    button: u32,
    x_px: f64,
    y_px: f64,
    mods: u16,
    clicks: u8,
) -> AnyoneMouseEvent {
    AnyoneMouseEvent {
        action,
        button,
        x_px,
        y_px,
        modifiers: mods,
        click_count: clicks,
    }
}

#[test]
fn mouse_routing_matrix() {
    for mode in [0, 1000, 1002, 1003] {
        for mods in [0, ANYONE_MOD_SHIFT] {
            let mut t = Terminal::new(20, 3).unwrap();
            t.write(b"alpha beta\r\ngamma delta\x1b[?1006h");
            if mode != 0 {
                t.write(format!("\x1b[?{mode}h").as_bytes());
            }
            assert_eq!(
                t.mouse_mode(),
                MouseMode {
                    reporting: mode != 0,
                    motion: mode == 1003
                }
            );
            let report = mode != 0 && mods == 0;
            let mut send = |action, button, x, y, clicks| {
                t.mouse(event(action, button, x, y, mods, clicks), true)
            };
            let wire = |when, expected: &[u8]| if when { expected.to_vec() } else { Vec::new() };
            assert_eq!(
                send(ANYONE_MOUSE_PRESS, ANYONE_MOUSE_LEFT, 12.0, 8.0, 2),
                (wire(report, b"\x1b[<0;2;1M"), !report),
                "mode {mode}, mods {mods}"
            );
            assert_eq!(
                send(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_LEFT, 59.0, 8.0, 0),
                (wire(report && mode != 1000, b"\x1b[<32;8;1M"), !report)
            );
            assert_eq!(
                send(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_LEFT, 60.0, 8.0, 0),
                (vec![], false)
            );
            assert_eq!(
                send(ANYONE_MOUSE_RELEASE, ANYONE_MOUSE_LEFT, 59.0, 8.0, 0),
                (wire(report, b"\x1b[<0;8;1m"), false)
            );
            assert_eq!(
                send(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_NONE, 8.0, 18.0, 0),
                (wire(report && mode == 1003, b"\x1b[<35;2;2M"), false)
            );
            assert_eq!(
                t.selection_text().unwrap(),
                if report { "" } else { "alpha beta" }
            );
        }
    }
}

#[test]
fn mouse_encoder_uses_modifiers_and_current_coordinates_format() {
    let mut t = Terminal::new(20, 3).unwrap();
    t.write(b"\x1b[?1000;1006h");
    let press = event(
        ANYONE_MOUSE_PRESS,
        ANYONE_MOUSE_RIGHT,
        9.0,
        17.0,
        ANYONE_MOD_CONTROL,
        1,
    );
    assert_eq!(t.mouse(press, true).0, b"\x1b[<18;2;2M");
    t.write(b"\x1b[?1016h");
    assert_eq!(t.mouse(press, true).0, b"\x1b[<18;9;17M");
    assert_eq!(
        t.mouse(
            AnyoneMouseEvent {
                button: ANYONE_MOUSE_MIDDLE,
                modifiers: 0,
                ..press
            },
            true
        )
        .0,
        b"\x1b[<1;9;17M"
    );
}

#[test]
fn padding_clicks_and_wheels_are_reported_at_the_nearest_grid_edge() {
    let mut t = Terminal::new(20, 3).unwrap();
    t.write(b"\x1b[?1000;1006h");
    let press = event(ANYONE_MOUSE_PRESS, ANYONE_MOUSE_LEFT, -1.0, -1.0, 0, 1);
    assert_eq!(t.mouse(press, true).0, b"\x1b[<0;1;1M");
    assert_eq!(
        t.mouse(
            AnyoneMouseEvent {
                action: ANYONE_MOUSE_RELEASE,
                x_px: 161.0,
                y_px: 50.0,
                click_count: 0,
                ..press
            },
            true
        )
        .0,
        b"\x1b[<0;20;3m"
    );
    assert_eq!(
        t.scroll(
            Scroll {
                lines: 1.0,
                x_px: -1.0,
                y_px: -1.0,
                modifiers: 0
            },
            true
        )
        .0,
        b"\x1b[<64;1;1M"
    );
}

#[test]
fn reporting_and_hover_follow_effective_ghostty_mode_including_x10() {
    let mut t = Terminal::new(16, 2).unwrap();
    t.write(b"alpha beta\x1b[?1003;1006h");
    let press = event(ANYONE_MOUSE_PRESS, ANYONE_MOUSE_LEFT, 9.0, 8.0, 0, 2);
    let hover = event(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_NONE, 1.0, 8.0, 0, 0);
    assert_eq!(
        t.mouse_mode(),
        MouseMode {
            reporting: true,
            motion: true
        }
    );
    assert_eq!(t.mouse(hover, true).0, b"\x1b[<35;1;1M");
    t.write(b"\x1b[?1000h"); // Still has the 1003 DEC bit, but the encoder is in 1000.
    assert_eq!(
        t.mouse_mode(),
        MouseMode {
            reporting: true,
            motion: false
        }
    );
    assert!(t.mouse(hover, true).0.is_empty());
    assert_eq!(t.mouse(press, true).0, b"\x1b[<0;2;1M");
    t.write(b"\x1b[?1003h\x1b[?1003l"); // 1000 DEC bit remains; tracking is now NONE.
    assert_eq!(t.mouse_mode(), MouseMode::default());
    assert_eq!(t.mouse(press, true), (vec![], true));
    assert_eq!(t.selection_text().unwrap(), "alpha");
    t.write(b"\x1b[?1006l\x1b[?9h");
    assert_eq!(
        t.mouse_mode(),
        MouseMode {
            reporting: true,
            motion: false
        }
    );
    assert_eq!(t.mouse(press, true).0, b"\x1b[M \x22\x21");
    assert!(
        t.mouse(
            AnyoneMouseEvent {
                action: ANYONE_MOUSE_RELEASE,
                ..press
            },
            true
        )
        .0
        .is_empty()
    );
}

#[test]
fn click_drag_and_shift_extend_copy_wide_and_cross_line_text() {
    let mut t = Terminal::new(16, 3).unwrap();
    t.write("one 中文 two\r\nAB CD".as_bytes());
    let click = |t: &mut Terminal, x: f64, y, count, mods| {
        let press = event(ANYONE_MOUSE_PRESS, ANYONE_MOUSE_LEFT, x, y, mods, count);
        t.mouse(press, true);
        t.mouse(
            AnyoneMouseEvent {
                action: ANYONE_MOUSE_RELEASE,
                ..press
            },
            true,
        );
        t.selection_text().unwrap()
    };
    assert_eq!(click(&mut t, 36.0, 8.0, 2, 0), "中文");
    assert_eq!(click(&mut t, 36.0, 8.0, 3, 0), "one 中文 two");
    assert_eq!(click(&mut t, 36.0, 8.0, 1, 0), "");
    assert_eq!(click(&mut t, 36.0, 8.0, 2, 0), "中文");
    assert_eq!(
        click(&mut t, 12.0, 24.0, 1, ANYONE_MOD_SHIFT),
        "中文 two\nAB"
    );
    click(&mut t, 0.0, 8.0, 1, 0);
    t.mouse(
        event(ANYONE_MOUSE_PRESS, ANYONE_MOUSE_LEFT, 32.1, 8.0, 0, 1),
        true,
    );
    t.mouse(
        event(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_LEFT, 14.0, 24.0, 0, 0),
        true,
    );
    t.mouse(
        event(ANYONE_MOUSE_RELEASE, ANYONE_MOUSE_LEFT, 14.0, 24.0, 0, 0),
        true,
    );
    assert_eq!(t.selection_text().unwrap(), "中文 two\nAB");
    // A release ends the local drag, including when it ends outside the grid.
    assert!(
        !t.mouse(
            event(ANYONE_MOUSE_MOTION, ANYONE_MOUSE_LEFT, 24.0, 24.0, 0, 0),
            true
        )
        .1
    );
}

#[test]
fn shift_single_click_anchors_farther_endpoint_in_both_directions() {
    let mut t = Terminal::new(16, 2).unwrap();
    t.write(b"say hello now");
    let click = |t: &mut Terminal, x, mods, clicks| {
        let press = event(ANYONE_MOUSE_PRESS, ANYONE_MOUSE_LEFT, x, 8.0, mods, clicks);
        t.mouse(press, true);
        t.mouse(
            AnyoneMouseEvent {
                action: ANYONE_MOUSE_RELEASE,
                ..press
            },
            true,
        );
        t.selection_text().unwrap()
    };
    assert_eq!(click(&mut t, 38.0, 0, 2), "hello");
    assert_eq!(click(&mut t, 1.0, ANYONE_MOD_SHIFT, 1), "say hello");
    assert_eq!(click(&mut t, 38.0, ANYONE_MOD_SHIFT, 2), "hello");
    assert_eq!(click(&mut t, 102.0, ANYONE_MOD_SHIFT, 1), "hello now");
    assert_eq!(click(&mut t, 42.0, ANYONE_MOD_SHIFT, 1), "ello now");
}

#[test]
fn shift_in_reporting_mode_restarts_and_clears_selection() {
    let mut t = Terminal::new(20, 3).unwrap();
    t.write(b"alpha beta\r\ngamma delta\x1b[?1003;1006h");
    let mut click = |action, x, y, count| {
        assert!(
            t.mouse(
                event(action, ANYONE_MOUSE_LEFT, x, y, ANYONE_MOD_SHIFT, count),
                true
            )
            .0
            .is_empty()
        );
        t.selection_text().unwrap()
    };
    assert_eq!(click(ANYONE_MOUSE_PRESS, 3.0, 8.0, 2), "alpha");
    click(ANYONE_MOUSE_RELEASE, 3.0, 8.0, 0);
    assert_eq!(click(ANYONE_MOUSE_PRESS, 3.0, 24.0, 3), "gamma delta");
    click(ANYONE_MOUSE_RELEASE, 3.0, 24.0, 0);
    assert_eq!(click(ANYONE_MOUSE_PRESS, 48.1, 8.0, 1), "");
    assert_eq!(click(ANYONE_MOUSE_MOTION, 79.9, 8.0, 0), "beta");
    click(ANYONE_MOUSE_RELEASE, 79.9, 8.0, 0);
    assert_eq!(click(ANYONE_MOUSE_PRESS, 0.1, 8.0, 1), "");
    assert_eq!(click(ANYONE_MOUSE_RELEASE, 0.1, 8.0, 0), "");
}

#[test]
fn held_buttons_keep_their_owner_across_shift_and_mode_changes() {
    let mut t = Terminal::new(20, 3).unwrap();
    t.write(b"alpha beta\x1b[?1002;1006h");
    let send = |t: &mut Terminal, action, button, x, mods| {
        t.mouse(
            event(
                action,
                button,
                x,
                8.0,
                mods,
                u8::from(action == ANYONE_MOUSE_PRESS),
            ),
            true,
        )
    };
    let (press, drag, release) = (
        ANYONE_MOUSE_PRESS,
        ANYONE_MOUSE_MOTION,
        ANYONE_MOUSE_RELEASE,
    );
    let (left, right, shift) = (ANYONE_MOUSE_LEFT, ANYONE_MOUSE_RIGHT, ANYONE_MOD_SHIFT);
    assert_eq!(send(&mut t, press, left, 0.1, shift), (vec![], false));
    assert_eq!(send(&mut t, drag, left, 39.9, 0), (vec![], true));
    assert_eq!(send(&mut t, release, left, 39.9, 0), (vec![], false));
    assert_eq!(t.selection_text().unwrap(), "alpha");

    // The right button remains reported even while a local left drag is active.
    send(&mut t, press, left, 48.1, shift);
    assert_eq!(send(&mut t, press, right, 9.0, 0).0, b"\x1b[<2;2;1M");
    assert_eq!(send(&mut t, drag, right, 17.0, shift).0, b"\x1b[<38;3;1M");
    assert_eq!(send(&mut t, release, right, 17.0, shift).0, b"\x1b[<6;3;1m");
    assert_eq!(send(&mut t, drag, left, 79.9, 0), (vec![], true));
    send(&mut t, release, left, 79.9, 0);
    assert_eq!(t.selection_text().unwrap(), "beta");

    t.write(b"\x1b[?1002l");
    assert_eq!(send(&mut t, press, left, 0.1, 0), (vec![], true));
    t.write(b"\x1b[?1002h");
    assert_eq!(send(&mut t, drag, left, 39.9, 0), (vec![], true));
    assert_eq!(send(&mut t, release, left, 39.9, 0), (vec![], false));
    assert_eq!(t.selection_text().unwrap(), "alpha");

    assert_eq!(send(&mut t, press, left, 9.0, 0).0, b"\x1b[<0;2;1M");
    t.write(b"\x1b[?1002l");
    assert_eq!(send(&mut t, drag, left, 17.0, 0), (vec![], false));
    t.write(b"\x1b[?1002h");
    assert_eq!(send(&mut t, release, left, 17.0, 0), (vec![], false));
    assert_eq!(t.selection_text().unwrap(), "alpha");
}

#[test]
fn formatter_joins_soft_wrap_and_copies_history_and_live_content() {
    let mut t = Terminal::new(6, 2).unwrap();
    t.write("ab中文xyz\r\nnext\r\nlast".as_bytes());
    assert!(t.select_all());
    assert_eq!(t.selection_text().unwrap(), "ab中文xyz\nnext\nlast");
    // The engine selection tracks positions, not a copy of their old text.
    t.write(b"\rLAST");
    assert_eq!(t.selection_text().unwrap(), "ab中文xyz\nnext\nLAST");
}

#[test]
fn presenting_details_never_clears_a_selection_or_returns_to_the_live_edge() {
    let mut t = Terminal::new(12, 2).unwrap();
    t.write(b"A\r\nB\r\nC");
    assert!(t.at_live_edge_without_selection());
    assert!(t.select_all());
    assert!(!t.at_live_edge_without_selection());
    assert_eq!(t.selection_text().unwrap(), "A\nB\nC");
    t.reset_input_view();
    t.scroll(
        Scroll {
            lines: 1.0,
            x_px: 0.0,
            y_px: 0.0,
            modifiers: 0,
        },
        true,
    );
    assert!(!t.at_live_edge_without_selection());
    assert_eq!(t.screen_text().unwrap(), "A\nB");
    t.reset_input_view();
    assert!(t.at_live_edge_without_selection());
}

#[test]
fn scroll_discards_fractions_on_reversal_and_at_both_viewport_edges() {
    let mut t = Terminal::new(8, 2).unwrap();
    t.write(b"A\r\nB\r\nC\r\nD\r\nE\r\nF");
    let scroll = |t: &mut Terminal, lines| {
        t.scroll(
            Scroll {
                lines,
                x_px: 0.0,
                y_px: 0.0,
                modifiers: 0,
            },
            true,
        )
        .1
    };
    assert!(scroll(&mut t, 2.0));
    assert!(!scroll(&mut t, 0.75));
    assert!(!scroll(&mut t, -0.75));
    assert!(scroll(&mut t, -0.25));
    assert_eq!(t.screen_text().unwrap(), "D\nE");
    assert!(scroll(&mut t, 3.75));
    assert_eq!(t.screen_text().unwrap(), "A\nB");
    assert_eq!(t.scroll_remainder, 0.0);
    assert!(!scroll(&mut t, 0.875));
    assert_eq!(t.scroll_remainder, 0.0);
    assert!(scroll(&mut t, -4.75));
    assert_eq!(t.screen_text().unwrap(), "E\nF");
    assert_eq!(t.scroll_remainder, 0.0);
    assert!(!scroll(&mut t, -0.875));
    assert_eq!(t.scroll_remainder, 0.0);
}

#[test]
fn scroll_reports_wheels_before_alternate_scroll_and_keeps_fractional_lines() {
    let mut t = Terminal::new(10, 2).unwrap();
    let scroll = |t: &mut Terminal, lines, modifiers| {
        t.scroll(
            Scroll {
                lines,
                x_px: 9.0,
                y_px: 17.0,
                modifiers,
            },
            true,
        )
    };
    t.write(b"\x1b[?1049;1007;1000;1006h");
    assert_eq!(scroll(&mut t, 0.25, 0), (vec![], false));
    assert_eq!(scroll(&mut t, 0.5, 0), (vec![], false));
    assert_eq!(
        scroll(&mut t, 1.25, ANYONE_MOD_SHIFT),
        (b"\x1b[<68;2;2M".repeat(2), false)
    );
    assert_eq!(scroll(&mut t, -1.0, 0), (b"\x1b[<65;2;2M".to_vec(), false));
    t.write(b"\x1b[?1000l\x1b[>7u");
    assert_eq!(scroll(&mut t, 1.0, 0), (b"\x1b[A".to_vec(), false));
    assert_eq!(scroll(&mut t, -1.0, 0), (b"\x1b[B".to_vec(), false));
    t.write(b"\x1b[?1h");
    assert_eq!(scroll(&mut t, 1.0, 0), (b"\x1bOA".to_vec(), false));
    assert_eq!(scroll(&mut t, -2.0, 0), (b"\x1bOB".repeat(2), false));
    t.write(b"\x1b[?1007l");
    assert_eq!(scroll(&mut t, 1.0, 0), (vec![], false));
    t.write(b"\x1b[?1049l\x1b[?1007hA\r\nB\r\nC");
    assert_eq!(scroll(&mut t, 1.0, 0), (vec![], true));
    assert_eq!(t.screen_text().unwrap(), "A\nB");
}
