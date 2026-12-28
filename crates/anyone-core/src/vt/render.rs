//! libghostty-vt 1.0.2 render.h/style.h bindings and dense host-side frame cache.
use super::{Handle, NO_VALUE, OUT_OF_SPACE, SUCCESS, Size, Terminal, ghostty_cell_get};
use crate::ffi::AnyoneText;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

pub(crate) const HOLD_LIMIT: std::time::Duration = std::time::Duration::from_secs(1);
const FULL: c_int = 2;
const INVERSE: u16 = 1 << 4; // Ghostty style flag, resolved before export.
pub const ANYONE_CELL_BOLD: u16 = 1 << 0;
pub const ANYONE_CELL_ITALIC: u16 = 1 << 1;
pub const ANYONE_CELL_FAINT: u16 = 1 << 2;
pub const ANYONE_CELL_HIDDEN: u16 = 1 << 5;
pub const ANYONE_CELL_STRIKE: u16 = 1 << 6;
pub const ANYONE_CELL_OVERLINE: u16 = 1 << 7;
pub const ANYONE_CELL_UNDERLINE_SHIFT: u16 = 8;
pub const ANYONE_CELL_UNDERLINE_MASK: u16 = 7 << ANYONE_CELL_UNDERLINE_SHIFT;
pub const ANYONE_CELL_WIDE: u16 = 1 << 11;
pub const ANYONE_CELL_SPACER: u16 = 1 << 12;
pub const ANYONE_CELL_SELECTED: u16 = 1 << 13;
const STYLE_MASK: u16 = ANYONE_CELL_BOLD
    | ANYONE_CELL_ITALIC
    | ANYONE_CELL_FAINT
    | ANYONE_CELL_HIDDEN
    | ANYONE_CELL_STRIKE
    | ANYONE_CELL_OVERLINE
    | ANYONE_CELL_UNDERLINE_MASK;

/// Dense row-major 16-byte cell. Colors are 0xAABBGGRR (RGBA bytes on macOS).
/// A zero background alpha means use the frame's default background.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct AnyoneRenderCell {
    /// One-based atlas slot; zero means no glyph.
    pub slot: u32,
    pub foreground: u32,
    pub background: u32,
    /// ANYONE_CELL_* bits; underline values: 0 none, 1 single, 2 double,
    /// 3 curly, 4 dotted, 5 dashed. SELECTED uses the frame selection
    /// background; the foreground is already corrected for low contrast.
    pub flags: u16,
    pub reserved: u16,
}
const _: () = assert!(size_of::<AnyoneRenderCell>() == 16);

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct AnyoneRenderCursor {
    pub x: u16,
    pub y: u16,
    pub visible: bool,
    pub blinking: bool,
    pub wide_tail: bool,
    /// 0 bar, 1 block, 2 underline, 3 hollow block.
    pub style: u8,
    pub color: u32,
}

#[repr(C)]
pub struct AnyoneMissingGlyph {
    pub slot: u32,
    /// BOLD, ITALIC and WIDE from ANYONE_CELL_*.
    pub flags: u16,
    pub text: AnyoneText,
}

#[repr(C)]
#[derive(Default)]
pub struct AnyoneFrame {
    pub cols: u16,
    pub rows: u16,
    pub cursor: AnyoneRenderCursor,
    pub foreground: u32,
    pub background: u32,
    pub selection_background: u32,
    pub generation: u64,
    /// Borrowed, along with each text, until the next render call for any
    /// session on this runtime, atlas reset, or runtime free, whichever occurs first.
    /// Session close/release and asynchronous screen replacement do not end the borrow.
    pub missing: *const AnyoneMissingGlyph,
    pub missing_count: usize,
    /// Whether these exact cells show the latest output rather than scrollback.
    pub at_live_edge: bool,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnyoneRenderResult {
    AnyoneUnchanged = 0,
    AnyoneDrawn = 1,
    AnyoneBufferTooSmall = 2,
    AnyoneAtlasFull = 3,
    AnyoneRenderUnknownSession = 4,
    AnyoneRenderError = 5,
}
use AnyoneRenderResult::*;

struct Glyph {
    slot: u32,
    flags: u16,
    text: Arc<[u8]>,
}

#[derive(Default)]
struct FrameGlyphs {
    missing: Vec<AnyoneMissingGlyph>,
    payloads: Vec<Glyph>,
}

// SAFETY: missing pointers refer to the owned, immutable Arc byte slices
// in payloads and are read-only while FrameGlyphs has multiple owners.
unsafe impl Send for FrameGlyphs {}
// SAFETY: the pointers in missing are used only to read Arc-owned immutable
// bytes; modifying either vector requires exclusive ownership of FrameGlyphs.
unsafe impl Sync for FrameGlyphs {}

#[derive(Default)]
pub(crate) struct Atlas {
    // Separate maps permit borrowed UTF-8 lookups with no heap key on hits.
    keys: [HashMap<Arc<[u8]>, u32>; 8],
    cols: u32,
    capacity: u32,
    next: u32,
    row_end_holes: Vec<u32>,
    generation: u64,
    pending: Vec<Glyph>,
    // The latest payload on this atlas survives session replacement/close
    // without pinning the terminal or its scrollback.
    published: Option<Arc<FrameGlyphs>>,
}

impl Atlas {
    pub(crate) fn end_frame_borrow(&mut self) {
        self.published = None;
    }

    pub fn reset(&mut self, cols: u16, rows: u16) -> u64 {
        self.end_frame_borrow();
        if cols == 0 || rows == 0 {
            return 0;
        }
        self.cols = cols.into();
        self.capacity = u32::from(cols) * u32::from(rows);
        self.next = 0;
        self.generation = self.generation.wrapping_add(1).max(1);
        for map in &mut self.keys {
            map.clear();
        }
        self.row_end_holes.clear();
        self.pending.clear();
        self.generation
    }

    fn key(flags: u16) -> usize {
        (flags & (ANYONE_CELL_BOLD | ANYONE_CELL_ITALIC)) as usize
            + 4 * usize::from(flags & ANYONE_CELL_WIDE != 0)
    }

    fn rollback(&mut self, next: u32, pending: usize) {
        // Undo LIFO hole consumption in reverse; holes created since the
        // checkpoint are outside the restored frontier and can be dropped.
        for glyph in self.pending.drain(pending..).rev() {
            self.keys[Self::key(glyph.flags)].remove(glyph.text.as_ref());
            let index = glyph.slot - 1;
            if index < next {
                self.row_end_holes.push(index);
            }
        }
        self.row_end_holes.retain(|&index| index < next);
        self.next = next;
    }

    fn slot(&mut self, text: &[u8], flags: u16) -> Result<u32> {
        let wide = flags & ANYONE_CELL_WIDE != 0;
        let map = &mut self.keys[Self::key(flags)];
        if let Some(&slot) = map.get(text) {
            return Ok(slot);
        }
        let index = if let Some(hole) = (!wide).then(|| self.row_end_holes.pop()).flatten() {
            hole
        } else {
            let width = 1 + u32::from(wide);
            if width > self.cols {
                return Err(AnyoneAtlasFull);
            }
            if wide && self.next < self.capacity && self.next % self.cols == self.cols - 1 {
                self.row_end_holes.push(self.next);
                self.next += 1;
            }
            if self.next + width > self.capacity {
                return Err(AnyoneAtlasFull);
            }
            let index = self.next;
            self.next += width;
            index
        };
        let slot = index + 1;
        let text = Arc::from(text);
        map.insert(Arc::clone(&text), slot);
        self.pending.push(Glyph {
            slot,
            flags: flags & (ANYONE_CELL_BOLD | ANYONE_CELL_ITALIC | ANYONE_CELL_WIDE),
            text,
        });
        Ok(slot)
    }
}

#[repr(C)]
struct RowSelection {
    size: usize,
    start_x: u16,
    end_x: u16,
}

#[repr(C)]
struct Cursor {
    size: usize,
    in_viewport: bool,
    x: u16,
    y: u16,
    wide_tail: bool,
    visible: bool,
    blinking: bool,
    password: bool,
    style: c_int,
}

/// Terminal defaults, in 0xRRGGBB (without alpha). ANSI entries 0–7 are the
/// standard colors and 8–15 are the bright colors. Explicit OSC overrides
/// stay in effect until the program resets them.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnyoneTerminalTheme {
    pub foreground: u32,
    pub background: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
}

impl Default for AnyoneTerminalTheme {
    fn default() -> Self {
        Self {
            foreground: 0xcdd3de,
            background: 0x1b1d2b,
            cursor: 0xf2d5cf,
            selection: 0x2e436e,
            // Match the 16 defaults of the pinned VT engine.
            ansi: [
                0x1d1f21, 0xcc6666, 0xb5bd68, 0xf0c674, 0x81a2be, 0xb294bb, 0x8abeb7, 0xc5c8c6,
                0x666666, 0xd54e53, 0xb9ca4a, 0xe7c547, 0x7aa6da, 0xc397d8, 0x70c0b1, 0xeaeaea,
            ],
        }
    }
}

impl AnyoneTerminalTheme {
    pub(crate) fn valid(&self) -> bool {
        [
            self.foreground,
            self.background,
            self.cursor,
            self.selection,
        ]
        .into_iter()
        .chain(self.ansi)
        .all(|color| color <= 0xffffff)
    }
}

fn rgb(color: u32) -> [u8; 3] {
    let [_, r, g, b] = color.to_be_bytes();
    [r, g, b]
}

impl Terminal {
    pub(crate) fn set_theme(&mut self, theme: &AnyoneTerminalTheme) -> bool {
        let handle = self.handle.as_ptr();
        let mut palette = [[0u8; 3]; 256];
        // SAFETY: exclusive, live handle. terminal.h data 25 copies 256
        // default RGBs (not the effective palette with program overrides).
        // Options 12–15 copy the RGBs synchronously. Keep 16–255 unchanged.
        unsafe {
            if super::ghostty_terminal_get(handle, 25, ptr::from_mut(&mut palette).cast())
                != SUCCESS
            {
                return false;
            }
            for (entry, color) in palette.iter_mut().zip(theme.ansi) {
                *entry = rgb(color);
            }
            for (opt, color) in [
                (12, theme.foreground),
                (13, theme.background),
                (14, theme.cursor),
            ] {
                if super::ghostty_terminal_set(handle, opt, rgb(color).as_ptr().cast()) != SUCCESS {
                    return false;
                }
            }
            if super::ghostty_terminal_set(handle, 15, palette.as_ptr().cast()) != SUCCESS {
                return false;
            }
        }
        self.selection_background = rgba(rgb(theme.selection));
        // Even a palette-only or selection-only change invalidates flattened
        // rows. Keep the shared glyphs and any outstanding frame borrow.
        if let Some(render) = &mut self.render {
            render.last = None;
        }
        true
    }
}

#[repr(C)]
struct Colors {
    size: usize,
    bg: [u8; 3],
    fg: [u8; 3],
    cursor: [u8; 3],
    has_cursor: bool,
    palette: [[u8; 3]; 256],
}

#[repr(C)]
#[derive(Default)]
struct Style {
    colors: [[u8; 4]; 3],
    flags: u16,
    reserved: u16,
}

#[repr(C)]
struct Buffer {
    ptr: *mut u8,
    cap: usize,
    len: usize,
}

mod sys;
#[cfg(test)]
mod tests;
use sys::*;

type Result<T> = std::result::Result<T, AnyoneRenderResult>;
fn check(code: c_int) -> Result<()> {
    (code == SUCCESS).then_some(()).ok_or(AnyoneRenderError)
}
fn output<T>(value: &mut T) -> *mut c_void {
    ptr::from_mut(value).cast()
}
fn rgba([r, g, b]: [u8; 3]) -> u32 {
    u32::from_le_bytes([r, g, b, 255])
}

fn luminance(color: u32) -> f32 {
    // Linearize sRGB once, without heap storage or powf in the cell loop.
    static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let x = i as f32 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    let [r, g, b, _] = color.to_le_bytes();
    0.2126 * LINEAR[r as usize] + 0.7152 * LINEAR[g as usize] + 0.0722 * LINEAR[b as usize]
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FrameKey {
    size: Size,
    cursor: AnyoneRenderCursor,
    fg: u32,
    bg: u32,
    generation: u64,
}

struct RenderState(Handle);

impl RenderState {
    fn new(allocator: *const c_void) -> Result<Self> {
        let mut state = Self(ptr::null_mut());
        // SAFETY: the allocator is NULL or the static test allocator; the output is exclusive.
        check(unsafe { ghostty_render_state_new(allocator, &mut state.0) })?;
        Ok(state)
    }

    fn cursor(&mut self, terminal: Handle) -> Result<(c_int, bool)> {
        let mut style = 0i32;
        let mut blinking = false;
        // SAFETY: both handles are live and exclusive under the session lock.
        // VISUAL_STYLE (10) and BLINKING (12) write a C enum and bool.
        unsafe {
            check(ghostty_render_state_begin_update(self.0, terminal))?;
            check(ghostty_render_state_end_update(self.0))?;
            check(ghostty_render_state_get(self.0, 10, output(&mut style)))?;
            check(ghostty_render_state_get(self.0, 12, output(&mut blinking)))?;
        }
        Ok((style, blinking))
    }
}

impl Drop for RenderState {
    fn drop(&mut self) {
        // SAFETY: exclusively owned; the destructor permits NULL.
        unsafe { ghostty_render_state_free(self.0) };
    }
}

pub(super) struct Render {
    state: RenderState,
    rows: Handle,
    cells: Handle,
    cache: Vec<AnyoneRenderCell>,
    scratch: Vec<u8>,
    last: Option<FrameKey>,
    copy_next: bool,
    glyphs: Arc<FrameGlyphs>,
}

impl Render {
    fn new() -> Result<Self> {
        #[cfg(not(test))]
        let allocator = ptr::null();
        #[cfg(test)]
        let allocator = tests::allocator();
        let mut render = Self {
            state: RenderState::new(allocator)?,
            rows: ptr::null_mut(),
            cells: ptr::null_mut(),
            cache: Vec::new(),
            scratch: Vec::new(),
            last: None,
            copy_next: false,
            glyphs: Arc::default(),
        };
        // SAFETY: outputs are exclusive; the allocator is NULL (default)
        // or an immutable static vtable for allocation-counting tests.
        unsafe {
            check(ghostty_render_state_row_iterator_new(
                allocator,
                &mut render.rows,
            ))?;
            check(ghostty_render_state_row_cells_new(
                allocator,
                &mut render.cells,
            ))?;
        }
        Ok(render)
    }

    fn frame(
        &mut self,
        terminal: Handle,
        size: Size,
        has_selection: bool,
        atlas: &mut Atlas,
        cells: &mut [MaybeUninit<AnyoneRenderCell>],
        out: &mut AnyoneFrame,
    ) -> Result<AnyoneRenderResult> {
        let width = usize::from(size.cols);
        let count = width * usize::from(size.rows);
        if cells.len() < count {
            return Ok(AnyoneBufferTooSmall);
        }
        // Take the last key before touching the engine. If any step fails, the
        // next call rebuilds every row (begin_update consumes terminal dirt).
        let last = self.last.take();
        let state = self.state.0;
        let mut dirty = 0i32;
        let mut cursor = Cursor {
            size: size_of::<Cursor>(),
            in_viewport: false,
            x: 0,
            y: 0,
            wide_tail: false,
            visible: false,
            blinking: false,
            password: false,
            style: 0,
        };
        let mut colors = Colors {
            size: size_of::<Colors>(),
            bg: [0; 3],
            fg: [0; 3],
            cursor: [0; 3],
            has_cursor: false,
            palette: [[0; 3]; 256],
        };
        // SAFETY: all handles are exclusive under the session lock. Output
        // pointers match DIRTY, CURSOR and COLORS (sized) in render.h.
        unsafe {
            check(ghostty_render_state_begin_update(state, terminal))?;
            check(ghostty_render_state_end_update(state))?;
            check(ghostty_render_state_get(state, 3, output(&mut dirty)))?;
            check(ghostty_render_state_get(state, 18, output(&mut cursor)))?;
            check(ghostty_render_state_get(state, 19, output(&mut colors)))?;
        }
        let key = FrameKey {
            size,
            fg: rgba(colors.fg),
            bg: rgba(colors.bg),
            generation: atlas.generation,
            cursor: AnyoneRenderCursor {
                x: if cursor.in_viewport { cursor.x } else { 0 },
                y: if cursor.in_viewport { cursor.y } else { 0 },
                wide_tail: cursor.in_viewport && cursor.wide_tail,
                visible: cursor.in_viewport && cursor.visible,
                blinking: cursor.blinking,
                style: cursor.style as u8,
                color: rgba(if colors.has_cursor {
                    colors.cursor
                } else {
                    colors.fg
                }),
            },
        };
        out.cursor = key.cursor;
        out.foreground = key.fg;
        out.background = key.bg;
        out.generation = key.generation;
        if dirty == 0 && last == Some(key) && !self.copy_next {
            self.last = last;
            return Ok(AnyoneUnchanged);
        }
        let rebuild = dirty == FULL
            || last.is_none_or(|old| {
                old.size != key.size
                    || old.fg != key.fg
                    || old.bg != key.bg
                    || old.generation != key.generation
            });
        self.cache.resize(count, AnyoneRenderCell::default());
        if rebuild || dirty != 0 {
            let mut row = self.rows;
            let mut y = 0;
            // SAFETY: ROW_ITERATOR / ROW_CELLS take pointers to matching
            // preallocated handles; iterators are positioned before reads.
            unsafe {
                check(ghostty_render_state_get(state, 4, output(&mut row)))?;
                while if rebuild {
                    ghostty_render_state_row_iterator_next(row)
                } else {
                    ghostty_render_state_row_iterator_next_dirty(row, &mut y)
                } {
                    let mut row_cells = self.cells;
                    check(ghostty_render_state_row_get(row, 3, output(&mut row_cells)))?;
                    let mut selection = RowSelection {
                        size: size_of::<RowSelection>(),
                        start_x: 0,
                        end_x: 0,
                    };
                    let mut selected = if has_selection {
                        match ghostty_render_state_row_get(row, 4, output(&mut selection)) {
                            SUCCESS => {
                                usize::from(selection.start_x).min(width)
                                    ..(usize::from(selection.end_x) + 1).min(width)
                            }
                            NO_VALUE => 0..0,
                            _ => return Err(AnyoneRenderError),
                        }
                    } else {
                        0..0
                    };
                    let start = usize::from(y) * width;
                    let cached = &mut self.cache[start..start + width];
                    for target in &mut *cached {
                        if !ghostty_render_state_row_cells_next(row_cells) {
                            return Err(AnyoneRenderError);
                        }
                        *target = read_cell(row_cells, key, atlas, &mut self.scratch)?;
                    }
                    if !selected.is_empty() {
                        // Engine ranges are cell-based but a wide glyph is
                        // drawn in two cells. Do not highlight half a glyph.
                        let is_wide_tail = |col: usize| {
                            col > 0
                                && col < width
                                && cached[col].flags & ANYONE_CELL_SPACER != 0
                                && cached[col - 1].flags & ANYONE_CELL_WIDE != 0
                        };
                        selected.start -= usize::from(is_wide_tail(selected.start));
                        selected.end += usize::from(is_wide_tail(selected.end));
                        let bg = luminance(out.selection_background);
                        for cell in &mut cached[selected] {
                            cell.flags |= ANYONE_CELL_SELECTED;
                            if cell.foreground != key.fg {
                                let fg = luminance(cell.foreground);
                                // A 2.25:1 floor catches dark/SGR 7 ink on the
                                // selection blue without erasing bright ANSI red.
                                if fg.max(bg) + 0.05 < 2.25 * (fg.min(bg) + 0.05) {
                                    cell.foreground = key.fg;
                                }
                            }
                        }
                    }
                    if rebuild {
                        y += 1;
                    }
                }
            }
        }
        // SAFETY: the successfully flattened snapshot is fully consumed; the
        // destination is exclusive and disjoint, with room for every cell.
        unsafe {
            check(ghostty_render_state_clean(state))?;
            ptr::copy_nonoverlapping(self.cache.as_ptr(), cells.as_mut_ptr().cast(), count);
        }
        self.last = Some(key);
        self.copy_next = false;
        // Publish only on success. The previous consumer has released its
        // runtime-wide guard before this call, so the vectors can be reused.
        if atlas.pending.is_empty() {
            return Ok(AnyoneDrawn);
        }
        let glyphs = Arc::get_mut(&mut self.glyphs).unwrap();
        glyphs.payloads.append(&mut atlas.pending);
        glyphs
            .missing
            .extend(glyphs.payloads.iter().map(|g| AnyoneMissingGlyph {
                slot: g.slot,
                flags: g.flags,
                text: AnyoneText {
                    ptr: g.text.as_ptr(),
                    len: g.text.len(),
                },
            }));
        out.missing = glyphs.missing.as_ptr();
        out.missing_count = glyphs.missing.len();
        atlas.published = Some(Arc::clone(&self.glyphs));
        Ok(AnyoneDrawn)
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        // SAFETY: exclusively owned, and each destructor permits NULL.
        unsafe {
            ghostty_render_state_row_cells_free(self.cells);
            ghostty_render_state_row_iterator_free(self.rows);
        }
    }
}

// SAFETY: the iterator is positioned on a live cell of this snapshot.
unsafe fn read_cell(
    cells: Handle,
    key: FrameKey,
    atlas: &mut Atlas,
    scratch: &mut Vec<u8>,
) -> Result<AnyoneRenderCell> {
    let (mut raw, mut wide) = (0u64, 0i32);
    let mut styled = false;
    // SAFETY: key/type pairs below match render.h and screen.h.
    unsafe {
        check(ghostty_render_state_row_cells_get(
            cells,
            1,
            output(&mut raw),
        ))?;
        check(ghostty_cell_get(raw, super::WIDE, output(&mut wide)))?;
        check(ghostty_render_state_row_cells_get(
            cells,
            8,
            output(&mut styled),
        ))?;
    }
    let mut style = Style::default();
    if styled {
        // SAFETY: positioned iterator, STYLE (2) writes a GhosttyStyle.
        check(unsafe { ghostty_render_state_row_cells_get(cells, 2, output(&mut style)) })?;
    }
    let color = |field| {
        let mut rgb = [0u8; 3];
        // SAFETY: called only for FG_COLOR (6) and BG_COLOR (5).
        match unsafe { ghostty_render_state_row_cells_get(cells, field, output(&mut rgb)) } {
            SUCCESS => Ok(Some(rgba(rgb))),
            NO_VALUE => Ok(None),
            _ => Err(AnyoneRenderError),
        }
    };
    let fg = if styled { color(6)? } else { None }.unwrap_or(key.fg);
    let bg = color(5)?;
    let (foreground, background) = if style.flags & INVERSE != 0 {
        (bg.unwrap_or(key.bg), fg)
    } else {
        (fg, bg.unwrap_or(0))
    };
    let flags = style.flags & STYLE_MASK
        | match wide {
            1 => ANYONE_CELL_WIDE,
            2 | 3 => ANYONE_CELL_SPACER,
            _ => 0,
        };
    let mut cell = AnyoneRenderCell {
        slot: 0,
        foreground,
        background,
        flags,
        reserved: 0,
    };
    if flags & (ANYONE_CELL_SPACER | ANYONE_CELL_HIDDEN) == 0 {
        let mut small = [0u8; 32];
        let mut data = Buffer {
            ptr: small.as_mut_ptr(),
            cap: small.len(),
            len: 0,
        };
        // SAFETY: GRAPHEMES_UTF8 (9) bounds writes by cap, returning required
        // byte count without copying if not enough. Reuse storage for long clusters.
        let bytes =
            match unsafe { ghostty_render_state_row_cells_get(cells, 9, output(&mut data)) } {
                SUCCESS => small.get(..data.len),
                OUT_OF_SPACE => {
                    scratch.resize(data.len, 0);
                    data.ptr = scratch.as_mut_ptr();
                    data.cap = scratch.len();
                    // SAFETY: still on the same live cell. The exclusive
                    // scratch buffer has the required capacity reported by
                    // GRAPHEMES_UTF8 and remains live for this retry.
                    check(unsafe {
                        ghostty_render_state_row_cells_get(cells, 9, output(&mut data))
                    })?;
                    scratch.get(..data.len)
                }
                _ => None,
            }
            .ok_or(AnyoneRenderError)?;
        // A bare space needs no atlas slot; decorators are independent.
        if !bytes.is_empty() && bytes != b" " {
            cell.slot = atlas.slot(bytes, flags)?;
        }
    }
    Ok(cell)
}

impl Terminal {
    pub(super) fn restore_cursor(&mut self) -> Result<(c_int, bool)> {
        let terminal = self.handle.as_ptr();
        if let Some(render) = &mut self.render {
            // Begin consumes terminal dirt. Leave it on the existing state
            // for the renderer, without calling clean.
            let cursor = render.state.cursor(terminal);
            if cursor.is_err() {
                render.last = None; // Force a full rebuild if the update consumed dirt before failing.
            }
            cursor
        } else {
            // No frame has been rendered. The first frame creates a fresh
            // Render with last == None and rebuilds every row even though
            // this temporary state consumes terminal dirt. Keep no grid or
            // iterator allocations resident for sessions never rendered.
            RenderState::new(ptr::null())?.cursor(terminal)
        }
    }

    pub(crate) fn request_frame_copy(&mut self) {
        if let Some(render) = &mut self.render {
            render.copy_next = true;
        }
    }

    pub(crate) fn render_frame(
        &mut self,
        atlas: &mut Atlas,
        cells: &mut [MaybeUninit<AnyoneRenderCell>],
        out: &mut AnyoneFrame,
    ) -> AnyoneRenderResult {
        atlas.end_frame_borrow();
        if let Some(render) = &mut self.render {
            let glyphs = Arc::get_mut(&mut render.glyphs).unwrap();
            glyphs.missing.clear();
            glyphs.payloads.clear();
        }
        out.cols = self.size.cols;
        out.rows = self.size.rows;
        if atlas.generation == 0 {
            return AnyoneRenderError;
        }
        if self.render_paused || self.receiver().render_held(Instant::now()) {
            return AnyoneUnchanged;
        }
        if self.render.is_none() {
            let Ok(render) = Render::new() else {
                return AnyoneRenderError;
            };
            self.render = Some(render);
        }
        let checkpoint = (atlas.next, atlas.pending.len());
        let has_selection = self.has_render_selection();
        out.selection_background = self.selection_background;
        let result = self
            .render
            .as_mut()
            .unwrap()
            .frame(
                self.handle.as_ptr(),
                self.size,
                has_selection,
                atlas,
                cells,
                out,
            )
            .unwrap_or_else(|result| result);
        if result == AnyoneRenderError {
            atlas.rollback(checkpoint.0, checkpoint.1);
        }
        if result == AnyoneDrawn {
            out.at_live_edge = self.at_live_edge();
        }
        if matches!(result, AnyoneDrawn | AnyoneUnchanged) {
            self.receiver().fallback_pending = false;
        }
        result
    }
}
