//! Copy the active selection through the engine's plain-text formatter.
use super::Terminal;
pub(crate) use crate::vt::formatter::FormatError as SelectionError;
use crate::vt::formatter::Formatter;

const COPY_LIMIT: usize = 32 * 1024 * 1024;
const INITIAL_CAPACITY: usize = 16 * 1024;

impl Terminal {
    pub(crate) fn selection_text(&self) -> Result<String, SelectionError> {
        self.selection_text_with_limit(COPY_LIMIT)
    }

    fn selection_text_with_limit(&self, limit: usize) -> Result<String, SelectionError> {
        let Some(selection) = self.selection().map_err(|_| SelectionError::Engine)? else {
            return Ok(String::new());
        };
        // SAFETY: the session lock keeps the terminal and selection live. UNWRAP
        // (2) and SELECTION (4) copy their options; the refs remain valid through format.
        let f = unsafe {
            let mut f = Formatter::new(self.handle.as_ptr())?;
            f.set(2, &true)?;
            f.set(4, &selection)?;
            f
        };
        String::from_utf8(f.format(limit, INITIAL_CAPACITY)?).map_err(|_| SelectionError::Engine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_copy_rejects_overflow_without_returning_partial_text() {
        let mut t = Terminal::new(32, 2).unwrap();
        let text = "α中文beta\r\nlast";
        t.write(text.as_bytes());
        assert!(t.select_all());
        let expected = "α中文beta\nlast";
        assert_eq!(
            t.selection_text_with_limit(expected.len()).unwrap(),
            expected
        );
        assert_eq!(
            t.selection_text_with_limit(expected.len() - 1),
            Err(SelectionError::TooLarge)
        );
        assert_eq!(
            t.selection_text_with_limit(0),
            Err(SelectionError::TooLarge)
        );
        assert_eq!(t.selection_text().unwrap(), expected);
    }
}
