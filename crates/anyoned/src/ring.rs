//! A bounded byte history addressed by absolute offsets, not buffer indices.
pub const CAPACITY: usize = 4 * 1024 * 1024;
const INITIAL: usize = 64 * 1024;

#[derive(Default)]
pub struct Ring {
    buf: Vec<u8>,
    head: u64,
    tail: u64,
}

impl Ring {
    pub fn head(&self) -> u64 {
        self.head
    }

    pub fn tail(&self) -> u64 {
        self.tail
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let tail = self
            .tail
            .checked_add(bytes.len() as u64)
            .expect("PTY offset overflow");
        let len = ((tail - self.head).min(CAPACITY as u64)) as usize;
        if len > self.buf.len() {
            let mut buf = vec![0; len.next_power_of_two().max(INITIAL)];
            let (a, b) = self.slices(self.head, CAPACITY).unwrap();
            copy_at(&mut buf, self.head, a);
            copy_at(&mut buf, self.head + a.len() as u64, b);
            self.buf = buf;
        }
        let keep = bytes.len().min(CAPACITY);
        copy_at(
            &mut self.buf,
            tail - keep as u64,
            &bytes[bytes.len() - keep..],
        );
        self.head = tail - len as u64;
        self.tail = tail;
    }

    /// At most `max` bytes, in order, in up to two slices across the wrap.
    pub fn slices(&self, from: u64, max: usize) -> Option<(&[u8], &[u8])> {
        if !(self.head..=self.tail).contains(&from) {
            return None;
        }
        let len = (self.tail - from).min(max as u64) as usize;
        if len == 0 {
            return Some((&[], &[]));
        }
        let start = (from % self.buf.len() as u64) as usize;
        let first = len.min(self.buf.len() - start);
        Some((&self.buf[start..start + first], &self.buf[..len - first]))
    }
}

fn copy_at(buf: &mut [u8], at: u64, bytes: &[u8]) {
    let start = (at % buf.len() as u64) as usize;
    let first = bytes.len().min(buf.len() - start);
    buf[start..start + first].copy_from_slice(&bytes[..first]);
    buf[..bytes.len() - first].copy_from_slice(&bytes[first..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_lazily_and_retains_only_the_last_capacity_bytes() {
        let mut ring = Ring::default();
        assert_eq!(ring.buf.capacity(), 0);
        ring.push(b"abc");
        assert_eq!(ring.buf.len(), INITIAL);
        ring.push(&vec![b'd'; INITIAL]);
        assert_eq!(ring.buf.len(), INITIAL * 2);
        assert_eq!(ring.slices(0, 4), Some((&b"abcd"[..], &b""[..])));
        ring.push(&vec![b'e'; CAPACITY]);
        assert_eq!(ring.head(), INITIAL as u64 + 3);
        assert_eq!(ring.tail(), (INITIAL + 3 + CAPACITY) as u64);
        assert!(ring.slices(ring.head() - 1, 1).is_none());
        assert!(ring.slices(ring.tail() + 1, 1).is_none());
        ring.push(b"xyz");
        let (a, b) = ring.slices(CAPACITY as u64 - 2, CAPACITY).unwrap();
        assert_eq!(a, b"ee");
        assert!(b[..b.len() - 3].iter().all(|&byte| byte == b'e'));
        assert_eq!(&b[b.len() - 3..], b"xyz");
        assert_eq!(ring.slices(ring.tail(), 1), Some((&b""[..], &b""[..])));
    }
}
