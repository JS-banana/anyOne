use super::*;
use std::alloc::{self, GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Duration;

// Count allocations only on this test's thread and only around the frame.
// Both Rust and Ghostty's render-state allocator use the same counter.
thread_local! { static ALLOCS: Cell<Option<usize>> = const { Cell::new(None) }; }
struct Counting;

#[global_allocator]
static GLOBAL: Counting = Counting;

fn count() {
    let _ = ALLOCS.try_with(|n| {
        if let Some(value) = n.get() {
            n.set(Some(value + 1));
        }
    });
}

// SAFETY: the counters don't allocate, and every allocation is delegated
// with its original layout to System, including reallocation/free.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: GlobalAlloc's caller provides a valid nonzero layout.
        unsafe { System.alloc(layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, len: usize) -> *mut u8 {
        count();
        // SAFETY: p came from System via this wrapper. The caller supplies
        // its original layout, exclusive access and a valid new size.
        unsafe { System.realloc(p, layout, len) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: p came from System via this wrapper and the caller
        // relinquishes the live block with its original layout.
        unsafe { System.dealloc(p, layout) }
    }
}

// allocator.h: resize and remap are optional; if NULL the engine allocates
// and copies itself. The vtable and context outlive every handle.
#[repr(C)]
struct Vtable {
    alloc: extern "C" fn(*mut c_void, usize, u8, usize) -> *mut c_void,
    resize: Option<extern "C" fn(*mut c_void, *mut c_void, usize, u8, usize, usize) -> bool>,
    remap: Option<extern "C" fn(*mut c_void, *mut c_void, usize, u8, usize, usize) -> *mut c_void>,
    free: unsafe extern "C" fn(*mut c_void, *mut c_void, usize, u8, usize),
    reserved: [usize; 4],
}

#[repr(C)]
struct Allocator {
    ctx: *mut c_void,
    vtable: &'static Vtable,
}
// SAFETY: the static descriptor has NULL context and an immutable vtable.
unsafe impl Sync for Allocator {}

pub(super) fn allocator() -> *const c_void {
    static ALLOCATOR: Allocator = Allocator {
        ctx: ptr::null_mut(),
        vtable: &Vtable {
            alloc: allocate,
            free,
            resize: None,
            remap: None,
            reserved: [0; 4],
        },
    };
    ptr::from_ref(&ALLOCATOR).cast()
}

extern "C" fn allocate(_: *mut c_void, len: usize, align: u8, _: usize) -> *mut c_void {
    let Some(layout) = layout(len, align) else {
        return ptr::null_mut();
    };
    // SAFETY: checked nonzero layout; free receives the same length/alignment.
    unsafe { alloc::alloc(layout).cast() }
}

unsafe extern "C" fn free(_: *mut c_void, p: *mut c_void, len: usize, align: u8, _: usize) {
    if let Some(layout) = layout(len, align) {
        // SAFETY: engine returns the original live pointer and layout from allocate.
        unsafe { alloc::dealloc(p.cast(), layout) }
    }
}

fn layout(len: usize, align: u8) -> Option<Layout> {
    (len != 0).then_some(())?;
    Layout::from_size_align(len, 1usize.checked_shl(u32::from(align))?).ok()
}

fn atlas() -> Atlas {
    let mut atlas = Atlas::default();
    assert_eq!(atlas.reset(32, 8), 1);
    atlas
}

fn initialized(cells: &[MaybeUninit<AnyoneRenderCell>]) -> Vec<AnyoneRenderCell> {
    // SAFETY: tests call only with a correctly sized array after Drawn.
    cells
        .iter()
        .map(|cell| unsafe { cell.assume_init() })
        .collect()
}

#[test]
fn frame_protocol_tracks_cursor_size_theme_and_dirty_cells() {
    let mut term = Terminal::new(8, 2).unwrap();
    let mut atlas = atlas();
    let mut cells = [MaybeUninit::uninit(); 16];
    let mut info = AnyoneFrame::default();
    assert_eq!(
        term.render_frame(&mut atlas, &mut [], &mut info),
        AnyoneBufferTooSmall
    );
    assert_eq!((info.cols, info.rows), (8, 2));
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    let background = info.background;
    let initial = initialized(&cells);
    let cursor = info.cursor;
    assert!(cursor.visible);
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneUnchanged
    );
    term.write(b"\x1b[?25l");
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    assert!(!info.cursor.visible);
    assert_eq!(initialized(&cells), initial);
    term.write(b"X");
    info = AnyoneFrame::default();
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    let updated = initialized(&cells);
    assert_ne!(updated[0].slot, 0);
    assert_eq!(updated[1..], initial[1..]);
    assert_eq!(info.missing_count, 1);
    // SAFETY: the only missing glyph is borrowed through the next frame.
    let glyph = unsafe { &*info.missing };
    assert_eq!(glyph.slot, updated[0].slot);
    assert_eq!(
        // SAFETY: this glyph's pointer and length refer to the atlas's
        // immutable bytes, before the next render invalidates the borrow.
        unsafe { std::slice::from_raw_parts(glyph.text.ptr, glyph.text.len) },
        b"X"
    );
    term.write(b"\x1b[?25h\x1b[5 q\x1b]11;#102030\x07");
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    assert_eq!((info.cursor.x, info.cursor.y, info.cursor.style), (1, 0, 0));
    assert!(info.cursor.visible && info.cursor.blinking);
    assert_ne!(info.background, background);
    assert_eq!(info.background, rgba([16, 32, 48]));
    assert!(term.resize(4, 4, 8, 16));
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    assert_eq!((info.cols, info.rows), (4, 4));
}

#[test]
fn live_theme_rebuilds_idle_rows_and_preserves_truecolor_and_selection() {
    let mut term = Terminal::new(8, 2).unwrap();
    let mut atlas = atlas();
    let mut cells = [MaybeUninit::uninit(); 16];
    let mut info = AnyoneFrame::default();
    term.write(b"A\x1b[31mB\x1b[38;2;17;34;51mC\x1b[m");
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    let earlier = initialized(&cells);
    let mut colors = AnyoneTerminalTheme {
        foreground: 0x242734,
        background: 0xfcfcfe,
        cursor: 0x1d212e,
        selection: 0xc4dcff,
        ..AnyoneTerminalTheme::default()
    };
    colors.ansi[1] = 0xb52542;
    info = AnyoneFrame::default();
    assert!(term.set_theme(&colors));
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    let updated = initialized(&cells);
    assert_eq!(info.foreground, rgba([36, 39, 52]));
    assert_eq!(info.background, rgba([252, 252, 254]));
    assert_eq!(info.cursor.color, rgba([29, 33, 46]));
    assert_eq!(info.selection_background, rgba([196, 220, 255]));
    assert_eq!(updated[0].foreground, info.foreground);
    assert_eq!(updated[1].foreground, rgba([181, 37, 66]));
    assert_eq!(earlier[2], updated[2]);
    assert_eq!(info.missing_count, 0);
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneUnchanged
    );
    colors.ansi[1] = 0xdadaef;
    assert!(term.set_theme(&colors));
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    assert_eq!(initialized(&cells)[1].foreground, rgba([218, 218, 239]));
    assert!(term.select_all());
    colors.selection = 0xdddcff;
    assert!(term.set_theme(&colors));
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    assert_eq!(info.selection_background, rgba([221, 220, 255]));
    assert_eq!(initialized(&cells)[1].foreground, info.foreground);
    assert_eq!(term.selection_text().unwrap(), "ABC");
}

#[test]
fn selection_marks_cells_and_invalidates_the_frame_without_output() {
    let mut term = Terminal::new(8, 2).unwrap();
    term.write("a中文 b".as_bytes());
    let mut atlas = atlas();
    let mut cells = [MaybeUninit::uninit(); 16];
    let frame = AnyoneFrame::default;
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut frame()),
        AnyoneDrawn
    );
    let original = initialized(&cells);
    assert!(term.select_all());
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut frame()),
        AnyoneDrawn
    );
    for (x, (current, old)) in initialized(&cells).into_iter().zip(&original).enumerate() {
        let selected = if x < 7 { ANYONE_CELL_SELECTED } else { 0 };
        assert_eq!(
            current,
            AnyoneRenderCell {
                flags: old.flags | selected,
                ..*old
            },
            "cell {x}"
        );
    }
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut frame()),
        AnyoneUnchanged
    );
    assert!(term.clear_selection());
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut frame()),
        AnyoneDrawn
    );
    assert_eq!(initialized(&cells), original);
}

#[test]
fn selection_hint_tracks_active_screen_and_engine_reset() {
    let mut t = Terminal::new(12, 2).unwrap();
    t.write(b"primary");
    assert!(t.select_all());
    assert!(t.has_render_selection());
    t.write(b"\x1b[?1049halternate");
    assert!(!t.has_render_selection());
    assert!(t.select_all());
    assert!(t.clear_selection());
    t.write(b"\x1b[?1049l");
    // 1049 restores the screen contents but this engine drops the selection.
    assert!(!t.has_render_selection());
    assert_eq!(t.selection_screens, 0);
    assert!(t.select_all());
    assert_eq!(t.selection_text().unwrap(), "primary");
    t.write(b"\x1bc");
    assert!(!t.has_render_selection());
    assert_eq!(t.selection_screens, 0);
}

#[test]
fn selection_at_a_wide_boundary_colors_both_halves() {
    use crate::ffi::*;
    let mut t = Terminal::new(8, 2).unwrap();
    t.write("abc中z".as_bytes());
    assert!(t.select_all());
    assert!(
        t.mouse(
            AnyoneMouseEvent {
                action: ANYONE_MOUSE_PRESS,
                button: ANYONE_MOUSE_LEFT,
                x_px: 25.0,
                y_px: 5.0,
                modifiers: ANYONE_MOD_SHIFT,
                click_count: 1,
            },
            true
        )
        .1
    );
    assert_eq!(t.selection_text().unwrap(), "abc中");
    let mut cells = [MaybeUninit::uninit(); 16];
    assert_eq!(
        t.render_frame(&mut atlas(), &mut cells, &mut AnyoneFrame::default()),
        AnyoneDrawn
    );
    let cells = initialized(&cells);
    assert!(
        cells[..5]
            .iter()
            .all(|c| c.flags & ANYONE_CELL_SELECTED != 0)
    );
    assert_eq!(cells[5].flags & ANYONE_CELL_SELECTED, 0);
}

#[test]
fn new_output_does_not_move_a_scrolled_viewport_or_show_its_cursor() {
    use crate::vt::pointer::Scroll;
    let mut t = Terminal::new(10, 2).unwrap();
    let mut atlas = atlas();
    let mut cells = [MaybeUninit::uninit(); 20];
    let mut frame = AnyoneFrame::default();
    t.write(b"A\r\nB\r\nC\r\nD\r\nE");
    assert_eq!(
        t.render_frame(&mut atlas, &mut cells, &mut frame),
        AnyoneDrawn
    );
    assert!(frame.cursor.visible);
    let request = Scroll {
        lines: 2.0,
        x_px: 0.0,
        y_px: 0.0,
        modifiers: 0,
    };
    assert_eq!(t.scroll(request, true), (vec![], true));
    assert_eq!(
        t.render_frame(&mut atlas, &mut cells, &mut frame),
        AnyoneDrawn
    );
    assert_eq!(t.screen_text().unwrap(), "B\nC");
    assert!(!frame.cursor.visible);
    assert!(!frame.at_live_edge);
    let before = initialized(&cells);
    t.write(b"\r\nF");
    assert_eq!(t.screen_text().unwrap(), "B\nC");
    let result = t.render_frame(&mut atlas, &mut cells, &mut frame);
    assert!(matches!(result, AnyoneDrawn | AnyoneUnchanged));
    assert!(!frame.cursor.visible);
    assert_eq!(initialized(&cells), before);
    assert!(t.reset_input_view());
    assert_eq!(
        t.render_frame(&mut atlas, &mut cells, &mut frame),
        AnyoneDrawn
    );
    assert_eq!(t.screen_text().unwrap(), "E\nF");
    assert!(frame.cursor.visible);
    assert!(frame.at_live_edge);
}

#[test]
fn frame_respects_sync_hold_and_timeout() {
    let mut term = Terminal::new(4, 2).unwrap();
    let mut atlas = atlas();
    let mut cells = [MaybeUninit::uninit(); 8];
    let frame = |term: &mut Terminal, atlas: &mut Atlas, cells: &mut [_]| {
        term.render_frame(atlas, cells, &mut AnyoneFrame::default())
    };
    assert_eq!(frame(&mut term, &mut atlas, &mut cells), AnyoneDrawn);
    term.write(b"\x1b[?2026hA");
    assert_eq!(frame(&mut term, &mut atlas, &mut cells), AnyoneUnchanged);
    // IO can drain the callback effects without releasing the render hold.
    let start = term.drain().held_since.unwrap();
    assert_eq!(frame(&mut term, &mut atlas, &mut cells), AnyoneUnchanged);
    std::thread::sleep(
        (start + HOLD_LIMIT + Duration::from_millis(10)).saturating_duration_since(Instant::now()),
    );
    assert_eq!(frame(&mut term, &mut atlas, &mut cells), AnyoneDrawn);
    assert_ne!(initialized(&cells)[0].slot, 0);
    // A scheduled timeout wakeup survives a continuous l/h transition
    // between the IO callback and the asynchronous render call.
    term.render_hold_elapsed();
    term.write(b"B\x1b[?2026l\x1b[?2026hC");
    assert!(term.drain().held_since.unwrap() > start);
    assert_eq!(frame(&mut term, &mut atlas, &mut cells), AnyoneDrawn);
    term.write(b"D");
    assert_eq!(frame(&mut term, &mut atlas, &mut cells), AnyoneUnchanged);
    term.write(b"\x1b[?2026l");
    assert_eq!(frame(&mut term, &mut atlas, &mut cells), AnyoneDrawn);
}

#[test]
fn frame_error_rolls_back_pending_glyphs_and_slots() {
    let mut atlas = Atlas::default();
    atlas.reset(3, 2);
    assert_eq!(atlas.slot(b"A", 0), Ok(1));
    assert_eq!(atlas.slot(b"B", 0), Ok(2));
    assert_eq!(atlas.slot(b"C", ANYONE_CELL_WIDE), Ok(4));
    atlas.pending.clear(); // Previously published; slot 3 is a row-end hole.

    let mut term = Terminal::new(2, 1).unwrap();
    term.write(b"XY");
    let mut cells = [MaybeUninit::uninit(); 3];
    // Deliberately mismatch the host's width: two glyphs are allocated,
    // then the third cell fails because the engine only has two columns.
    term.size.cols = 3;
    let mut info = AnyoneFrame::default();
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneRenderError
    );
    assert_eq!(info.missing_count, 0);
    assert!(atlas.pending.is_empty());
    assert_eq!(atlas.next, 5);
    assert_eq!(atlas.row_end_holes, [2]);
    assert!(!atlas.keys[0].contains_key(b"X".as_slice()));
    assert!(!atlas.keys[0].contains_key(b"Y".as_slice()));

    term.size.cols = 2;
    term.write(b"\rZ ");
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    assert_eq!(info.missing_count, 1);
    // SAFETY: Drawn exposed one initialized entry; no new frame or reset
    // has invalidated the glyph list, and the terminal and atlas are live.
    let glyph = unsafe { &*info.missing };
    assert_eq!(glyph.slot, 3);
    assert_eq!(
        // SAFETY: this live entry borrows the bytes from the atlas's glyph
        // storage, which is immutable for the lifetime of this frame.
        unsafe { std::slice::from_raw_parts(glyph.text.ptr, glyph.text.len) },
        b"Z"
    );
}

#[test]
fn atlas_wide_slots_do_not_cross_a_row_and_full_frame_can_retry() {
    let mut atlas = Atlas::default();
    assert_eq!(atlas.reset(3, 2), 1);
    assert_eq!(atlas.slot(b"A", 0), Ok(1));
    assert_eq!(atlas.slot(b"B", 0), Ok(2));
    assert_eq!(atlas.slot(b"A", ANYONE_CELL_WIDE), Ok(4));
    assert_eq!(atlas.slot(b"A", ANYONE_CELL_WIDE), Ok(4));
    assert_eq!(atlas.slot(b"A", ANYONE_CELL_BOLD), Ok(3));
    assert_eq!(atlas.slot(b"A", ANYONE_CELL_ITALIC), Ok(6));
    assert_eq!(atlas.slot(b"new", 0), Err(AnyoneAtlasFull));

    let mut term = Terminal::new(8, 1).unwrap();
    term.write("A中A".as_bytes());
    let mut cells = [MaybeUninit::uninit(); 8];
    let mut info = AnyoneFrame::default();
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneAtlasFull
    );
    assert_eq!(info.missing_count, 0);
    assert_eq!(atlas.reset(4, 2), 2);
    assert_eq!(
        term.render_frame(&mut atlas, &mut cells, &mut info),
        AnyoneDrawn
    );
    let cells = initialized(&cells);
    assert_eq!(info.generation, 2);
    assert_eq!(info.missing_count, 2);
    assert_eq!(
        (cells[0].slot, cells[1].slot, cells[2].slot, cells[3].slot),
        (1, 2, 0, 1)
    );
    assert_ne!(cells[1].flags & ANYONE_CELL_WIDE, 0);
    assert_ne!(cells[2].flags & ANYONE_CELL_SPACER, 0);
}

#[test]
fn cell_styles_are_resolved_without_using_private_engine_bits() {
    let mut term = Terminal::new(12, 2).unwrap();
    term.write(b"\x1b[1;2;3;9;53;38;5;196;48;2;1;2;3mA\x1b[7mB\x1b[0;7mC\x1b[0;8mD\x1b[0m");
    for kind in 1..=5 {
        term.write(format!("\x1b[4:{kind}m_").as_bytes());
    }
    let mut cells = [MaybeUninit::uninit(); 24];
    let mut info = AnyoneFrame::default();
    assert_eq!(
        term.render_frame(&mut atlas(), &mut cells, &mut info),
        AnyoneDrawn
    );
    let cells = initialized(&cells);
    assert_eq!(
        cells[0].flags,
        ANYONE_CELL_BOLD
            | ANYONE_CELL_ITALIC
            | ANYONE_CELL_FAINT
            | ANYONE_CELL_STRIKE
            | ANYONE_CELL_OVERLINE
    );
    assert_eq!(cells[0].foreground, rgba([255, 0, 0]));
    assert_eq!(cells[0].background, rgba([1, 2, 3]));
    assert_eq!(cells[1].foreground, cells[0].background);
    assert_eq!(cells[1].background, cells[0].foreground);
    assert_eq!(cells[2].foreground, info.background);
    assert_eq!(cells[2].background, info.foreground);
    assert_eq!(cells[3].flags, ANYONE_CELL_HIDDEN);
    assert_eq!(cells[3].slot, 0);
    for (i, cell) in cells[4..9].iter().enumerate() {
        assert_eq!(
            cell.flags & ANYONE_CELL_UNDERLINE_MASK,
            ((i as u16) + 1) << ANYONE_CELL_UNDERLINE_SHIFT
        );
    }
}

#[test]
fn no_frame_allocations_with_warm_grid_and_atlas() {
    let mut term = Terminal::new(16, 2).unwrap();
    let mut atlas = atlas();
    let mut cells = [MaybeUninit::uninit(); 32];
    let mut draw = |term: &mut Terminal| {
        let mut info = AnyoneFrame::default();
        let result = term.render_frame(&mut atlas, &mut cells, &mut info);
        (result, info.missing_count)
    };
    let text = "\x1b[H\x1b[1;3;38;5;22mA中A\x1b[0m";
    term.write(text.as_bytes());
    assert_eq!(draw(&mut term), (AnyoneDrawn, 2));
    let selected = |term: &mut Terminal| {
        assert!(term.select_all());
    };
    for (bytes, change_selection, expected) in [
        (b"".as_slice(), false, AnyoneUnchanged),
        (text.as_bytes(), false, AnyoneDrawn),
        (b"\x1b[?25l", false, AnyoneDrawn),
        (b"", true, AnyoneDrawn),
        (text.as_bytes(), false, AnyoneDrawn),
    ] {
        if change_selection {
            selected(&mut term);
        }
        term.write(bytes);
        ALLOCS.set(Some(0));
        let actual = draw(&mut term);
        let allocations = ALLOCS.replace(None);
        assert_eq!(actual, (expected, 0));
        assert_eq!(allocations, Some(0));
    }
}
