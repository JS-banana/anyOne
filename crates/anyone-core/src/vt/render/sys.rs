use super::{Handle, c_int, c_void};

unsafe extern "C" {
    pub(super) fn ghostty_render_state_new(allocator: *const c_void, out: *mut Handle) -> c_int;
    pub(super) fn ghostty_render_state_free(state: Handle);
    pub(super) fn ghostty_render_state_begin_update(state: Handle, terminal: Handle) -> c_int;
    pub(super) fn ghostty_render_state_end_update(state: Handle) -> c_int;
    pub(super) fn ghostty_render_state_clean(state: Handle) -> c_int;
    pub(super) fn ghostty_render_state_get(state: Handle, key: c_int, out: *mut c_void) -> c_int;
    pub(super) fn ghostty_render_state_row_iterator_new(
        allocator: *const c_void,
        out: *mut Handle,
    ) -> c_int;
    pub(super) fn ghostty_render_state_row_iterator_free(rows: Handle);
    pub(super) fn ghostty_render_state_row_iterator_next(rows: Handle) -> bool;
    pub(super) fn ghostty_render_state_row_iterator_next_dirty(rows: Handle, y: *mut u16) -> bool;
    pub(super) fn ghostty_render_state_row_get(rows: Handle, key: c_int, out: *mut c_void)
    -> c_int;
    pub(super) fn ghostty_render_state_row_cells_new(
        allocator: *const c_void,
        out: *mut Handle,
    ) -> c_int;
    pub(super) fn ghostty_render_state_row_cells_free(cells: Handle);
    pub(super) fn ghostty_render_state_row_cells_next(cells: Handle) -> bool;
    pub(super) fn ghostty_render_state_row_cells_get(
        cells: Handle,
        key: c_int,
        out: *mut c_void,
    ) -> c_int;
}
