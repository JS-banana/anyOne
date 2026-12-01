//! Nonblocking framing and fair input scheduling on one shared socket.
#[cfg(test)]
mod tests;

use super::{Message, Request, protocol};
use crate::io::kqueue::{Queue, event};
use protocol::{MAX_DATA, Uuid};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::{Duration, Instant},
};

// A full frame, including the fixed output header.
const IO_BUDGET: usize = MAX_DATA + 4 + 1 + 36 + 8 + 4;

pub(in crate::io) struct Socket {
    stream: UnixStream,
    receive: Receive,
    control: VecDeque<Vec<u8>>,
    closes: VecDeque<Vec<u8>>,
    input: HashMap<Uuid, Input>,
    writers: VecDeque<Uuid>,
    sending: Vec<u8>,
    sending_kind: FrameKind,
    sent: usize,
    watching_write: bool,
}

#[derive(PartialEq, Eq)]
enum FrameKind {
    Control,
    Close,
    Input(Uuid),
}

#[derive(Default)]
struct Input {
    chunks: VecDeque<Vec<u8>>,
    offset: usize,
}

impl Socket {
    pub fn new(stream: UnixStream, queue: &Queue) -> io::Result<Self> {
        queue.change(event(
            stream.as_raw_fd() as usize,
            libc::EVFILT_READ,
            libc::EV_ADD,
            0,
            0,
            0,
        ))?;
        Ok(Self {
            stream,
            receive: Receive::new(),
            control: VecDeque::new(),
            closes: VecDeque::new(),
            input: HashMap::new(),
            writers: VecDeque::new(),
            sending: Vec::new(),
            sending_kind: FrameKind::Control,
            sent: 0,
            watching_write: false,
        })
    }

    pub fn has_buffered(&self) -> bool {
        self.receive.pos < self.receive.end || self.receive.deferred.is_some()
    }

    pub fn read(&mut self, ready: bool) -> io::Result<Vec<Message>> {
        self.receive.read(&mut self.stream, ready)
    }

    pub fn control(&mut self, frame: Vec<u8>) {
        self.control.push_back(frame);
    }

    pub fn close(&mut self, uuid: Uuid) {
        self.discard_input(uuid);
        if let Ok(frame) = (Request::Close {
            request_id: 0,
            uuid,
        })
        .encode()
        {
            self.closes.push_back(frame);
        }
    }

    /// Finish queued explicit closes, not session input or new launches.
    /// Don't wait for the daemon to reap the children.
    pub fn finish_closes(&mut self, queue: &Queue) {
        if !self.pending_close() {
            return;
        }
        self.control.clear();
        self.input.clear();
        self.writers.clear();
        // A frame already partially written must be finished before close.
        if self.sending_kind != FrameKind::Close && self.sent == 0 {
            self.clear_sending();
        }
        let fd = self.stream.as_raw_fd() as usize;
        if queue
            .change(event(fd, libc::EVFILT_READ, libc::EV_DELETE, 0, 0, 0))
            .is_err()
        {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        let mut events = [std::mem::MaybeUninit::uninit(); 4];
        while Instant::now() < deadline && self.flush().is_ok() && self.pending_close() {
            if self.watch_write(queue).is_err()
                || queue.timer(Some((deadline, true))).is_err()
                || queue.wait(&mut events, false).is_err()
            {
                break;
            }
        }
    }

    fn pending_close(&self) -> bool {
        self.sending_kind == FrameKind::Close || !self.closes.is_empty()
    }

    pub fn input(&mut self, uuid: Uuid, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let chunks = &mut self
            .input
            .entry(uuid)
            .or_insert_with(|| {
                self.writers.push_back(uuid);
                Input::default()
            })
            .chunks;
        // Coalesce adjacent keystrokes if the socket is already backed up.
        if let Some(last) = chunks
            .back_mut()
            .filter(|last| last.len() + bytes.len() <= MAX_DATA)
        {
            last.extend(bytes);
        } else {
            chunks.push_back(bytes);
        }
    }

    pub fn discard_input(&mut self, uuid: Uuid) {
        self.input.remove(&uuid);
        self.writers.retain(|&writer| writer != uuid);
        // Completely unsent frames can be discarded, but a written prefix
        // must be completed to keep the shared stream aligned.
        if self.sent == 0 && self.sending_kind == FrameKind::Input(uuid) {
            self.clear_sending();
        }
    }

    pub fn send_round(&mut self, queue: &Queue, writable: bool) -> io::Result<()> {
        // On the leading edge try the nonblocking write directly. Wait on
        // kqueue only while bytes actually remain after the optimistic send.
        if writable || !self.watching_write {
            self.flush()?;
        }
        self.watch_write(queue)
    }

    fn watch_write(&mut self, queue: &Queue) -> io::Result<()> {
        let watch = !self.sending.is_empty()
            || !self.control.is_empty()
            || self.pending_close()
            || !self.writers.is_empty();
        if watch != self.watching_write {
            queue.change(event(
                self.stream.as_raw_fd() as usize,
                libc::EVFILT_WRITE,
                if watch { libc::EV_ADD } else { libc::EV_DELETE },
                0,
                0,
                0,
            ))?;
            self.watching_write = watch;
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut budget = IO_BUDGET;
        while budget > 0 {
            if self.sending.is_empty() && !self.stage()? {
                break;
            }
            let end = self.sending.len().min(self.sent + budget);
            match self.stream.write(&self.sending[self.sent..end]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.sent += n;
                    budget -= n;
                    if self.sent == self.sending.len() {
                        self.clear_sending();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn clear_sending(&mut self) {
        self.sending.clear();
        self.sending_kind = FrameKind::Control;
        self.sent = 0;
    }

    fn stage(&mut self) -> io::Result<bool> {
        if let Some(frame) = self.closes.pop_front() {
            self.sending = frame;
            self.sending_kind = FrameKind::Close;
            return Ok(true);
        }
        if let Some(frame) = self.control.pop_front() {
            self.sending = frame;
            return Ok(true);
        }
        let Some(uuid) = self.writers.pop_front() else {
            return Ok(false);
        };
        let input = self
            .input
            .get_mut(&uuid)
            .expect("scheduled writer has input");
        let first = input.chunks.front().expect("scheduled writer has a chunk");
        let end = first.len().min(input.offset + MAX_DATA);
        let bytes = first[input.offset..end].to_vec();
        if end == first.len() {
            input.chunks.pop_front();
            input.offset = 0;
        } else {
            input.offset = end;
        }
        if input.chunks.is_empty() {
            self.input.remove(&uuid);
        } else {
            self.writers.push_back(uuid);
        }
        // Success arrives as session-scoped byte credits, not a reply.
        self.sending = Request::Input {
            request_id: 0,
            uuid,
            bytes,
        }
        .encode()?;
        self.sending_kind = FrameKind::Input(uuid);
        Ok(true)
    }
}

struct Receive {
    buf: [u8; IO_BUDGET],
    pos: usize,
    end: usize,
    frame: Vec<u8>,
    frame_end: usize,
    deferred: Option<Message>,
}

impl Receive {
    fn new() -> Self {
        Self {
            buf: [0; IO_BUDGET],
            pos: 0,
            end: 0,
            frame: Vec::new(),
            frame_end: 0,
            deferred: None,
        }
    }

    fn read(&mut self, stream: &mut UnixStream, ready: bool) -> io::Result<Vec<Message>> {
        if ready && self.pos == self.end && self.deferred.is_none() {
            loop {
                match stream.read(&mut self.buf) {
                    Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                    Ok(n) => {
                        self.pos = 0;
                        self.end = n;
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }
        }
        let mut frames = Vec::new();
        let mut budget = MAX_DATA;
        while let Some(frame) = self
            .deferred
            .take()
            .map_or_else(|| self.next(), |f| Ok(Some(f)))?
        {
            let len = match &frame {
                Message::Output { bytes, .. } => bytes.len(),
                Message::Attached {
                    truncated: true,
                    restore,
                    ..
                } => restore.len(),
                _ => 0,
            };
            if len > budget {
                self.deferred = Some(frame);
                break;
            }
            budget -= len;
            frames.push(frame);
        }
        Ok(frames)
    }

    fn next(&mut self) -> io::Result<Option<Message>> {
        if self.frame_end == 0 {
            self.copy(4);
            let Ok(prefix) = self.frame.as_slice().try_into() else {
                return Ok(None);
            };
            self.frame_end = 4 + protocol::frame_len(prefix)?;
        }
        self.copy(self.frame_end);
        if self.frame.len() != self.frame_end {
            return Ok(None);
        }
        let message = Message::decode(&self.frame);
        self.frame.clear();
        self.frame_end = 0;
        message.map(Some)
    }

    fn copy(&mut self, end: usize) {
        let len = (end - self.frame.len()).min(self.end - self.pos);
        self.frame
            .extend_from_slice(&self.buf[self.pos..self.pos + len]);
        self.pos += len;
    }
}
