//! A bounded byte history addressed by absolute offsets, not buffer indices.
use crate::protocol::MAX_DATA;
use std::io;

pub const CAPACITY: usize = 4 * 1024 * 1024;
const BLOCK: usize = MAX_DATA;

pub struct Ring {
    // Grow by allocating only the blocks touched by output. Unlike resizing a
    // contiguous Vec, this neither copies history nor leaves old large malloc
    // allocations behind while a session grows to fill the ring.
    blocks: Box<[Option<Box<[u8]>>]>,
    tail: u64,
}

impl Default for Ring {
    fn default() -> Self {
        Self::new(CAPACITY)
    }
}

impl Ring {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            blocks: (0..capacity / BLOCK).map(|_| None).collect(),
            tail: 0,
        }
    }

    pub(crate) fn capacity(&self) -> usize {
        self.blocks.len() * BLOCK
    }

    pub fn head(&self) -> u64 {
        self.tail.saturating_sub(self.capacity() as u64)
    }

    pub fn tail(&self) -> u64 {
        self.tail
    }

    pub fn push(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.tail = self
            .tail
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| io::Error::other("PTY offset space exhausted"))?;
        let keep = bytes.len().min(self.capacity());
        let mut bytes = &bytes[bytes.len() - keep..]; // keep <= input length.
        let mut at = self.tail - keep as u64;
        while !bytes.is_empty() {
            let (slot, offset) = self.location(at);
            // location's modulo bounds slot and offset. Clamp the write to
            // both the remaining source and the fixed-size destination block.
            let block = self.blocks[slot].get_or_insert_with(|| vec![0; BLOCK].into_boxed_slice());
            let n = bytes.len().min(BLOCK - offset);
            let (chunk, rest) = bytes.split_at(n);
            block[offset..offset + n].copy_from_slice(chunk);
            bytes = rest;
            at += n as u64;
        }
        Ok(())
    }

    /// Up to `min(max, MAX_DATA)` bytes in order, possibly crossing a block
    /// boundary (including the last block wrapping around to the first).
    pub fn slices(&self, from: u64, max: usize) -> Option<(&[u8], &[u8])> {
        if !(self.head()..=self.tail).contains(&from) {
            return None;
        }
        let len = (self.tail - from).min(max.min(MAX_DATA) as u64) as usize;
        if len == 0 {
            return Some((&[], &[]));
        }
        let (slot, offset) = self.location(from);
        let first = len.min(BLOCK - offset);
        let block = self.blocks.get(slot)?.as_deref()?;
        let rest = if first == len {
            &[]
        } else {
            self.blocks
                .get((slot + 1) % self.blocks.len())?
                .as_deref()?
                .get(..len - first)?
        };
        Some((block.get(offset..offset + first)?, rest))
    }

    fn location(&self, at: u64) -> (usize, usize) {
        let index = (at % self.capacity() as u64) as usize;
        (index / BLOCK, index % BLOCK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflowing_ring_offset_is_an_error() {
        let mut ring = Ring {
            tail: u64::MAX,
            ..Ring::default()
        };
        assert!(ring.push(b"x").is_err());
        assert_eq!(ring.tail(), u64::MAX);
    }

    #[test]
    fn grows_lazily_and_retains_only_the_last_capacity_bytes() {
        let mut ring = Ring::default();
        let allocated = |r: &Ring| r.blocks.iter().flatten().count();
        assert_eq!(allocated(&ring), 0);
        ring.push(b"abc").unwrap();
        assert_eq!(allocated(&ring), 1);
        ring.push(&vec![b'd'; BLOCK]).unwrap();
        assert_eq!(allocated(&ring), 2);
        assert_eq!(ring.slices(0, 4), Some((&b"abcd"[..], &b""[..])));
        ring.push(&vec![b'e'; CAPACITY]).unwrap();
        assert_eq!(allocated(&ring), CAPACITY / BLOCK);
        assert_eq!(ring.head(), BLOCK as u64 + 3);
        assert_eq!(ring.tail(), (BLOCK + 3 + CAPACITY) as u64);
        assert!(ring.slices(ring.head() - 1, 1).is_none());
        assert!(ring.slices(ring.tail() + 1, 1).is_none());
        ring.push(b"xyz").unwrap();
        let (a, b) = ring.slices(CAPACITY as u64 - 2, 4).unwrap();
        assert_eq!((a, b), (&b"ee"[..], &b"ee"[..]));
        let (a, b) = ring.slices(ring.tail() - 4, 4).unwrap();
        assert_eq!((a, b), (&b"exyz"[..], &b""[..]));
        assert_eq!(ring.slices(ring.tail(), 1), Some((&b""[..], &b""[..])));
    }
}
