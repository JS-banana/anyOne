//! libghostty-vt 1.0.2 render.h/style.h bindings and dense host-side frame cache.
use super::{Handle, OUT_OF_SPACE, SUCCESS, Size, Terminal, ghostty_cell_get};
use crate::ffi::AnyoneText;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::sync::Arc;
use std::time::Instant;

pub(crate) const HOLD_LIMIT: std::time::Duration = std::time::Duration::from_secs(1);
const NO_VALUE: c_int = -4;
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
pub const ANYONE_CELL_SELECTED: u16 = 1 << 13; // Reserved for M1-c.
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
    /// 3 curly, 4 dotted, 5 dashed. SELECTED is reserved and currently unset.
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
    pub generation: u64,
    /// Borrowed, along with each text, until the next render call for this
    /// ID, explicit session close, or runtime free, whichever occurs first.
    pub missing: *const AnyoneMissingGlyph,
    pub missing_count: usize,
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
pub(crate) struct Atlas {
    // Separate maps permit borrowed UTF-8 lookups with no heap key on hits.
    keys: [HashMap<Arc<[u8]>, u32>; 8],
    cols: u32,
    capacity: u32,
    next: u32,
    row_end_holes: Vec<u32>,
    generation: u64,
    pending: Vec<Glyph>,
}

impl Atlas {
    pub fn reset(&mut self, cols: u16, rows: u16) -> u64 {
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

    fn slot(&mut self, text: &[u8], flags: u16) -> Result<u32> {
        let wide = flags & ANYONE_CELL_WIDE != 0;
        let key =
            (flags & (ANYONE_CELL_BOLD | ANYONE_CELL_ITALIC)) as usize + 4 * usize::from(wide);
        let map = &mut self.keys[key];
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct FrameKey {
    size: Size,
    cursor: AnyoneRenderCursor,
    fg: u32,
    bg: u32,
    generation: u64,
}

pub(super) struct Render {
    state: Handle,
    rows: Handle,
    cells: Handle,
    cache: Vec<AnyoneRenderCell>,
    scratch: Vec<u8>,
    last: Option<FrameKey>,
    missing: Vec<AnyoneMissingGlyph>,
    payloads: Vec<Glyph>,
}

impl Render {
    fn new() -> Result<Self> {
        let mut render = Self {
            state: ptr::null_mut(),
            rows: ptr::null_mut(),
            cells: ptr::null_mut(),
            cache: Vec::new(),
            scratch: Vec::new(),
            last: None,
            missing: Vec::new(),
            payloads: Vec::new(),
        };
        #[cfg(not(test))]
        let allocator = ptr::null();
        #[cfg(test)]
        let allocator = tests::allocator();
        // SAFETY: outputs are exclusive; the allocator is NULL (default)
        // or an immutable static vtable for allocation-counting tests.
        unsafe {
            check(ghostty_render_state_new(allocator, &mut render.state))?;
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
        atlas: &mut Atlas,
        cells: &mut [MaybeUninit<AnyoneRenderCell>],
        out: &mut AnyoneFrame,
    ) -> Result<AnyoneRenderResult> {
        if atlas.generation == 0 {
            return Err(AnyoneRenderError);
        }
        let width = usize::from(size.cols);
        let count = width * usize::from(size.rows);
        if cells.len() < count {
            return Ok(AnyoneBufferTooSmall);
        }
        // Take the last key before touching the engine. If any step fails, the
        // next call rebuilds every row (begin_update consumes terminal dirt).
        let last = self.last.take();
        let state = self.state;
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
        if dirty == 0 && last == Some(key) {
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
                    let start = usize::from(y) * width;
                    for target in &mut self.cache[start..start + width] {
                        if !ghostty_render_state_row_cells_next(row_cells) {
                            return Err(AnyoneRenderError);
                        }
                        *target = read_cell(row_cells, key, atlas, &mut self.scratch)?;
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
        // Don't acknowledge new glyphs on a failed frame. Arc payloads keep
        // these borrows alive even if the runtime's atlas is reset meanwhile.
        self.payloads.append(&mut atlas.pending);
        self.missing
            .extend(self.payloads.iter().map(|g| AnyoneMissingGlyph {
                slot: g.slot,
                flags: g.flags,
                text: AnyoneText {
                    ptr: g.text.as_ptr(),
                    len: g.text.len(),
                },
            }));
        if !self.missing.is_empty() {
            out.missing = self.missing.as_ptr();
            out.missing_count = self.missing.len();
        }
        Ok(AnyoneDrawn)
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        // SAFETY: exclusively owned, and each destructor permits NULL.
        unsafe {
            ghostty_render_state_row_cells_free(self.cells);
            ghostty_render_state_row_iterator_free(self.rows);
            ghostty_render_state_free(self.state);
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
    pub(crate) fn render_frame(
        &mut self,
        atlas: &mut Atlas,
        cells: &mut [MaybeUninit<AnyoneRenderCell>],
        out: &mut AnyoneFrame,
    ) -> AnyoneRenderResult {
        if let Some(render) = &mut self.render {
            render.missing.clear();
            render.payloads.clear();
        }
        out.cols = self.size.cols;
        out.rows = self.size.rows;
        if self.receiver().render_held(Instant::now()) {
            return AnyoneUnchanged;
        }
        if self.render.is_none() {
            let Ok(render) = Render::new() else {
                return AnyoneRenderError;
            };
            self.render = Some(render);
        }
        let result = self
            .render
            .as_mut()
            .unwrap()
            .frame(self.handle.as_ptr(), self.size, atlas, cells, out)
            .unwrap_or_else(|result| result);
        if matches!(result, AnyoneDrawn | AnyoneUnchanged) {
            self.receiver().fallback_pending = false;
        }
        result
    }
}
