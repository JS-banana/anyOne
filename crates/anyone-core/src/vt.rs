use std::ffi::{c_int, c_void};
use std::ptr::{self, NonNull};

// libghostty-vt 1.0.2: terminal.h, point.h, grid_ref.h and screen.h.
// These ABI types never leave this module; the handle is neither Send nor Sync.
type Handle = *mut c_void;
const SUCCESS: c_int = 0;
const ACTIVE: c_int = 0;
const CODEPOINT: c_int = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct Coordinate {
    x: u16,
    y: u32,
}

#[repr(C)]
union PointValue {
    coordinate: Coordinate,
    padding: [u64; 2],
}

#[repr(C)]
struct Point {
    tag: c_int,
    value: PointValue,
}

#[repr(C)]
struct GridRef {
    node: Handle,
    x: u16,
    y: u16,
}

unsafe extern "C" {
    fn ghostty_terminal_new(
        allocator: *const c_void,
        out: *mut Handle,
        cols: u16,
        rows: u16,
    ) -> c_int;
    fn ghostty_terminal_free(terminal: Handle);
    fn ghostty_terminal_vt_write(terminal: Handle, data: *const u8, len: usize);
    fn ghostty_terminal_grid_ref(terminal: Handle, point: Point, out: *mut GridRef) -> c_int;
    fn ghostty_grid_ref_cell(reference: *const GridRef, out: *mut u64) -> c_int;
    fn ghostty_cell_get(cell: u64, data: c_int, out: *mut c_void) -> c_int;
}

pub(super) struct Terminal(NonNull<c_void>);

impl Terminal {
    pub(super) fn new(cols: u16, rows: u16) -> Option<Self> {
        if cols == 0 || rows == 0 {
            return None;
        }
        let mut handle = ptr::null_mut();
        // SAFETY: valid output, nonzero dimensions, and NULL selects the default allocator.
        let result = unsafe { ghostty_terminal_new(ptr::null(), &mut handle, cols, rows) };
        if result != SUCCESS {
            return None;
        }
        NonNull::new(handle).map(Self)
    }

    pub(super) fn write(&mut self, bytes: &[u8]) {
        // SAFETY: live exclusive handle; the input is borrowed only for this call.
        unsafe { ghostty_terminal_vt_write(self.0.as_ptr(), bytes.as_ptr(), bytes.len()) }
    }

    pub(super) fn cell(&mut self, x: u16, y: u32) -> Option<char> {
        let mut value = PointValue { padding: [0; 2] };
        value.coordinate = Coordinate { x, y };
        let point = Point { tag: ACTIVE, value };
        let mut reference = GridRef {
            node: ptr::null_mut(),
            x: 0,
            y: 0,
        };
        let mut cell = 0;
        let mut codepoint = 0u32;
        // SAFETY: the grid reference is local and used only before any terminal mutation.
        // The output type for CODEPOINT is uint32_t.
        let ok = unsafe {
            ghostty_terminal_grid_ref(self.0.as_ptr(), point, &mut reference) == SUCCESS
                && ghostty_grid_ref_cell(&reference, &mut cell) == SUCCESS
                && ghostty_cell_get(cell, CODEPOINT, (&mut codepoint as *mut u32).cast()) == SUCCESS
        };
        if ok { char::from_u32(codepoint) } else { None }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner of the handle from ghostty_terminal_new.
        unsafe { ghostty_terminal_free(self.0.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feeds_and_reads_a_cell() {
        assert!(Terminal::new(0, 1).is_none());
        let mut terminal = Terminal::new(10, 2).unwrap();
        terminal.write("中x".as_bytes());
        assert_eq!(terminal.cell(0, 0), Some('中'));
        assert_eq!(terminal.cell(2, 0), Some('x'));
        assert_eq!(terminal.cell(10, 0), None);
    }
}
