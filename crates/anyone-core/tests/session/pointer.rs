use crate::support::{Runtime, borrowed};
use AnyoneRenderResult::*;
use anyone_core::ffi::{AnyoneStatus::*, *};
use std::{mem::MaybeUninit, ptr};

fn selection(rt: &Runtime, id: u64) -> String {
    // SAFETY: rt owns the live handle, including while the snapshot is fenced.
    let result = unsafe { anyone_session_selection_text(rt.raw, id) };
    assert_eq!(result.status, AnyoneOk);
    let text = if result.text.len == 0 {
        assert!(result.text.ptr.is_null());
        String::new()
    } else {
        // SAFETY: the owned result still holds the initialized UTF-8 range.
        String::from_utf8(
            unsafe { std::slice::from_raw_parts(result.text.ptr, result.text.len) }.to_vec(),
        )
        .unwrap()
    };
    // SAFETY: free the original result once, after the byte borrow ends.
    unsafe { anyone_screen_text_free(result) };
    text
}

pub fn scrollback_selection_and_typing() {
    let rt = Runtime::new(false);
    let id = rt.shell_in(
        r#"/bin/stty raw -echo || exit 2; printf 'A\r\nB\r\nC\r\nD\r\nE\033]2;history-ready\007'; exec /bin/cat > /dev/null"#,
        "/tmp", 12, 2,
    ).id;
    rt.until(|ev| ev.id == id && ev.title == "history-ready");
    rt.visible(id);
    let dirty = || rt.until(|ev| ev.id == id && ev.kind == AnyoneEventKind::AnyoneDirty);
    dirty();
    let scroll = |lines| {
        assert_eq!(
            // SAFETY: rt owns the live runtime referenced by this closure.
            unsafe { anyone_session_scroll(rt.raw, id, lines, 5.0, 5.0, 0) },
            AnyoneOk
        );
    };
    // SAFETY: rt owns the live handle and glyph reset takes only scalar dimensions.
    assert_ne!(unsafe { anyone_glyphs_reset(rt.raw, 32, 8) }, 0);
    let mut cells = [MaybeUninit::<AnyoneRenderCell>::uninit(); 24];
    let mut draw = || {
        let mut frame = AnyoneFrame::default();
        // SAFETY: writable, correctly sized, disjoint outputs and live runtime.
        let result = unsafe {
            anyone_render_frame(
                rt.raw,
                id,
                cells.as_mut_ptr().cast(),
                size_of_val(&cells),
                &mut frame,
            )
        };
        assert_eq!(result, AnyoneDrawn);
        // SAFETY: a Drawn result initialized all 24 entries.
        (frame, cells.map(|cell| unsafe { cell.assume_init() }))
    };
    let (bottom, live) = draw();
    assert!(bottom.cursor.visible);
    assert_eq!(rt.screen(id).unwrap(), "D\nE");
    scroll(0.25);
    assert_eq!(selection(&rt, id), ""); // also fences the prior input
    assert_eq!(rt.screen(id).unwrap(), "D\nE");
    scroll(1.75);
    dirty();
    assert_eq!(rt.screen(id).unwrap(), "B\nC");
    let (history, visible) = draw();
    assert!(!history.cursor.visible);
    assert_ne!(visible[0].slot, live[0].slot);
    let glyph = |frame: &AnyoneFrame, cell: AnyoneRenderCell| -> String {
        assert!(frame.missing_count > 0 && !frame.missing.is_null());
        // SAFETY: this is called on the latest Drawn with its missing payload
        // still borrowed and the glyph for this fixture having just been seen.
        let glyph = unsafe { std::slice::from_raw_parts(frame.missing, frame.missing_count) }
            .iter()
            .find(|glyph| glyph.slot == cell.slot)
            .unwrap();
        // SAFETY: the glyph text points to the runtime's live atlas bytes.
        String::from_utf8(
            unsafe { std::slice::from_raw_parts(glyph.text.ptr, glyph.text.len) }.to_vec(),
        )
        .unwrap()
    };
    assert_eq!(glyph(&history, visible[0]), "B");
    let mouse = AnyoneMouseEvent {
        action: ANYONE_MOUSE_PRESS,
        button: ANYONE_MOUSE_LEFT,
        x_px: 3.0,
        y_px: 4.0,
        modifiers: 0,
        click_count: 3,
    };
    assert_eq!(
        // SAFETY: the runtime and event stay live for the call.
        unsafe { anyone_session_mouse(rt.raw, id, &mouse) },
        AnyoneOk
    );
    dirty();
    assert_eq!(selection(&rt, id), "B");
    let (_, selected) = draw();
    assert_ne!(selected[0].flags & ANYONE_CELL_SELECTED, 0);
    let key = |key_code, text| {
        assert_eq!(
            // SAFETY: the event, its borrowed UTF-8 text and the runtime live through the call.
            unsafe {
                anyone_session_key(
                    rt.raw,
                    id,
                    &AnyoneKeyEvent {
                        action: ANYONE_KEY_PRESS,
                        key_code,
                        modifiers: 0,
                        text: borrowed(text),
                        unmodified: borrowed(text),
                        composing: false,
                    },
                )
            },
            AnyoneOk
        );
    };
    key(0x38, ""); // Shift alone preserves both selection and viewport.
    assert_eq!(selection(&rt, id), "B");
    assert_eq!(rt.screen(id).unwrap(), "B\nC");
    key(0x00, "a");
    dirty();
    assert_eq!(selection(&rt, id), "");
    assert_eq!(rt.screen(id).unwrap(), "D\nE");
    let (restored, cells) = draw();
    assert!(restored.cursor.visible);
    assert_eq!(cells, live);

    // Both accepted paste and IME input use the same reset path. Rejection
    // must leave the selection and the historical viewport unchanged.
    scroll(1.0);
    // SAFETY: rt lives throughout; the text borrows a static literal.
    unsafe {
        assert_eq!(anyone_session_select_all(rt.raw, id), AnyoneOk);
        assert_eq!(
            anyone_session_paste(rt.raw, id, borrowed("\x1b"), false),
            AnyoneUnsafe
        );
        assert_eq!(selection(&rt, id), "A\nB\nC\nD\nE");
        assert_eq!(rt.screen(id).unwrap(), "C\nD");
        assert_eq!(
            anyone_session_paste(rt.raw, id, borrowed("paste"), false),
            AnyoneOk
        );
        assert_eq!(selection(&rt, id), "");
        assert_eq!(rt.screen(id).unwrap(), "D\nE");
        scroll(1.0);
        assert_eq!(anyone_session_select_all(rt.raw, id), AnyoneOk);
        assert_eq!(anyone_session_text(rt.raw, id, borrowed("中文")), AnyoneOk);
    }
    assert_eq!(selection(&rt, id), "");
    assert_eq!(rt.screen(id).unwrap(), "D\nE");
}

pub fn rejects_invalid_pointer_input() {
    let rt = Runtime::new(false);
    let text = b"replay";
    // SAFETY: the runtime and the replay's input are live through registration.
    let id = unsafe { anyone_session_replay(rt.raw, text.as_ptr(), text.len(), 12, 2, 8, 16) };
    assert_ne!(id, 0);
    let good = AnyoneMouseEvent {
        action: ANYONE_MOUSE_PRESS,
        button: ANYONE_MOUSE_LEFT,
        x_px: 3.0,
        y_px: 4.0,
        modifiers: 0,
        click_count: 1,
    };
    // SAFETY: the live runtime and readable events satisfy the input contract;
    // NULL event is explicitly rejected.
    unsafe {
        assert_eq!(
            anyone_session_mouse(rt.raw, id, ptr::null()),
            AnyoneInvalidArgument
        );
        for bad in [
            AnyoneMouseEvent { action: 3, ..good },
            AnyoneMouseEvent { button: 4, ..good },
            AnyoneMouseEvent {
                button: ANYONE_MOUSE_NONE,
                ..good
            },
            AnyoneMouseEvent {
                click_count: 4,
                ..good
            },
            AnyoneMouseEvent {
                click_count: 0,
                ..good
            },
            AnyoneMouseEvent {
                modifiers: 0x8000,
                ..good
            },
            AnyoneMouseEvent {
                x_px: f64::NAN,
                ..good
            },
            AnyoneMouseEvent {
                y_px: f64::INFINITY,
                ..good
            },
        ] {
            assert_eq!(
                anyone_session_mouse(rt.raw, id, &bad),
                AnyoneInvalidArgument
            );
        }
        for (delta, x, y, mods) in [
            (f64::NAN, 2.0, 3.0, 0),
            (257.0, 2.0, 3.0, 0),
            (1.0, f64::INFINITY, 3.0, 0),
            (1.0, 2.0, f64::NEG_INFINITY, 0),
            (1.0, 2.0, 3.0, 0x8000),
        ] {
            assert_eq!(
                anyone_session_scroll(rt.raw, id, delta, x, y, mods),
                AnyoneInvalidArgument
            );
        }
        assert_eq!(
            anyone_session_mouse(rt.raw, id + 1, &good),
            AnyoneUnknownSession
        );
    }
}
