//! Nonblocking framing and fair input scheduling on one shared socket.
#[cfg(test)]
mod tests;

use super::{Message, Request, protocol};
use crate::io::InputSource;
use crate::io::kqueue::{Queue, event};
use anyoned::bench_stats;
use protocol::{MAX_DATA, Uuid};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::{Duration, Instant},
};

// A full frame, including the fixed output header.
const IO_BUDGET: usize = MAX_DATA + 4 + 1 + 36 + 8 + 4;
// Input IDs are socket-local; the lower half is reserved for driver requests.
pub(in crate::io) const FIRST_INPUT_REQUEST: u32 = 1 << 31;

pub(in crate::io) struct Socket {
    stream: UnixStream,
    receive: Receive,
    control: VecDeque<(Option<SpawnFrame>, Vec<u8>)>,
    closes: VecDeque<Vec<u8>>,
    input: HashMap<Uuid, Input>,
    outstanding: HashMap<Uuid, VecDeque<SentInput>>,
    next_input_request: u32,
    writers: VecDeque<Uuid>,
    sending: Vec<u8>,
    sending_kind: FrameKind,
    sent: usize,
    watching_write: bool,
}

#[derive(PartialEq, Eq)]
enum FrameKind {
    Control,
    Spawn(SpawnFrame),
    Close,
    Input(Uuid, SentInput),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SpawnFrame {
    request: u32,
    deadline: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SentInput {
    request_id: u32,
    remaining: usize,
    charged: bool,
    source: InputSource,
}

struct InputChunk {
    bytes: Vec<u8>,
    source: InputSource,
}

#[derive(Default)]
struct Input {
    chunks: VecDeque<InputChunk>,
    offset: usize,
}

impl Socket {
    pub fn peer_process(&self, pid: libc::pid_t) -> Option<super::DaemonProcess> {
        super::peer_process(&self.stream, pid)
    }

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
            outstanding: HashMap::new(),
            next_input_request: FIRST_INPUT_REQUEST,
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
        self.control.push_back((None, frame));
    }

    pub fn spawn(&mut self, request: u32, frame: Vec<u8>, deadline: Instant) {
        self.control
            .push_back((Some(SpawnFrame { request, deadline }), frame));
    }

    /// A prefix on the wire cannot be withdrawn without closing this socket.
    /// A complete frame may already have started a child; List will decide.
    pub fn cancel_spawn(&mut self, request: u32) -> bool {
        if matches!(self.sending_kind, FrameKind::Spawn(frame) if frame.request == request) {
            if self.sent != 0 {
                return false;
            }
            self.clear_sending();
        }
        self.control
            .retain(|(spawn, _)| spawn.is_none_or(|frame| frame.request != request));
        true
    }

    pub fn close(&mut self, uuid: Uuid, request_id: u32) {
        self.forget_input(uuid);
        if let Ok(frame) = (Request::Close { request_id, uuid }).encode() {
            self.closes.push_back(frame);
        }
    }

    /// Finish queued explicit closes, not session input or new launches.
    /// Don't wait for the daemon to reap the children.
    pub fn finish_closes(&mut self, queue: &Queue) {
        if !self.pending_close() {
            return;
        }
        // Finishing a partial Spawn could launch a process after cancellation
        // or expiry. Drop the connection instead. Persisted workspace close
        // intents will be reissued at the next inventory.
        if self.sent != 0 && matches!(self.sending_kind, FrameKind::Spawn(_)) {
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

    pub fn input(&mut self, uuid: Uuid, bytes: Vec<u8>, source: InputSource) {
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
            .filter(|last| last.source == source && last.bytes.len() + bytes.len() <= MAX_DATA)
        {
            last.bytes.extend(bytes);
        } else {
            chunks.push_back(InputChunk { bytes, source });
        }
    }

    pub fn discard_input(&mut self, uuid: Uuid) {
        self.input.remove(&uuid);
        self.writers.retain(|&writer| writer != uuid);
        // anyoned may still flush input it accepted before losing ownership.
        // Keep those entries in FIFO order so those credits can't release new
        // reservations after another Attach on the same socket.
        if let Some(frames) = self.outstanding.get_mut(&uuid) {
            if frames.is_empty() {
                self.outstanding.remove(&uuid);
            } else {
                for frame in frames {
                    frame.charged = false;
                }
            }
        }
        // Completely unsent frames can be discarded, but a written prefix
        // must be completed to keep the shared stream aligned.
        if let FrameKind::Input(current, input) = &mut self.sending_kind
            && *current == uuid
        {
            if self.sent == 0 {
                self.clear_sending();
            } else {
                input.charged = false;
            }
        }
    }

    pub fn forget_input(&mut self, uuid: Uuid) {
        self.discard_input(uuid);
        self.outstanding.remove(&uuid);
        if let FrameKind::Input(current, input) = &mut self.sending_kind
            && *current == uuid
        {
            input.remaining = 0;
        }
    }

    pub fn acknowledge_input(&mut self, uuid: Uuid, mut bytes: usize) -> (usize, bool) {
        let Some(frames) = self.outstanding.get_mut(&uuid) else {
            return (0, false);
        };
        let mut credited = 0usize;
        let mut user_written = false;
        while bytes != 0
            && let Some(frame) = frames.front_mut()
        {
            let flushed = frame.remaining.min(bytes);
            if frame.charged {
                credited = credited.saturating_add(flushed);
                user_written |= frame.source == InputSource::Keyboard && flushed > 0;
            }
            frame.remaining = frame.remaining.saturating_sub(flushed);
            bytes = bytes.saturating_sub(flushed);
            if frame.remaining == 0 {
                frames.pop_front();
            }
        }
        if credited == 0 && frames.is_empty() {
            self.outstanding.remove(&uuid);
        }
        (credited, user_written)
    }

    pub fn reject_input(&mut self, request_id: u32) -> Option<(Uuid, usize, bool)> {
        // A rejected frame produces no byte credits. Its error arrives before
        // any credits for later requests, which the daemon processes in order.
        let (uuid, frames, index) = self.outstanding.iter_mut().find_map(|(&uuid, frames)| {
            let index = frames
                .iter()
                .position(|input| input.request_id == request_id)?;
            Some((uuid, frames, index))
        })?;
        let input = frames.remove(index)?;
        if !input.charged && frames.is_empty() {
            self.outstanding.remove(&uuid);
        }
        input
            .charged
            .then_some((uuid, input.remaining, input.source != InputSource::Passive))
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
            // A descheduled worker can cross the deadline within one round.
            if let FrameKind::Spawn(frame) = self.sending_kind
                && Instant::now() >= frame.deadline
            {
                if self.sent != 0 {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                self.clear_sending();
                continue;
            }
            let end = self.sending.len().min(self.sent + budget);
            let result = self.stream.write(&self.sending[self.sent..end]);
            bench_stats::SOCKET_WRITE.record(result.as_ref().map_or(-1, |&n| n as isize));
            match result {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.sent += n;
                    budget -= n;
                    if self.sent == self.sending.len() {
                        if let FrameKind::Input(uuid, input) = self.sending_kind
                            && input.remaining != 0
                        {
                            self.outstanding.entry(uuid).or_default().push_back(input);
                        }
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
        if let Some((spawn, frame)) = self.control.pop_front() {
            self.sending = frame;
            self.sending_kind = spawn.map_or(FrameKind::Control, FrameKind::Spawn);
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
        let end = first.bytes.len().min(input.offset + MAX_DATA);
        let bytes = first.bytes[input.offset..end].to_vec();
        let source = first.source;
        if end == first.bytes.len() {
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
        // Success arrives as session-scoped byte credits, not a reply. Give
        // each frame an ID so a rejection can remove that frame from the FIFO.
        let request_id = self.next_input_request;
        self.next_input_request = request_id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("input request ID space exhausted"))?;
        let remaining = bytes.len();
        self.sending = Request::Input {
            request_id,
            uuid,
            bytes,
        }
        .encode()?;
        self.sending_kind = FrameKind::Input(
            uuid,
            SentInput {
                request_id,
                remaining,
                charged: true,
                source,
            },
        );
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
                let result = stream.read(&mut self.buf);
                bench_stats::SOCKET_READ.record(result.as_ref().map_or(-1, |&n| n as isize));
                match result {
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
            if self.frame.is_empty()
                && let Some(prefix) = self.buf[self.pos..self.end].first_chunk()
            {
                let len = 4 + protocol::frame_len(*prefix)?;
                let end = self.pos + len;
                if end <= self.end {
                    // Decode the common case directly from the socket buffer.
                    let frame = &self.buf[self.pos..end];
                    self.pos = end;
                    return Self::decode(frame).map(Some);
                }
                self.frame_end = len;
            } else {
                self.copy(4);
                let Ok(prefix) = self.frame.as_slice().try_into() else {
                    return Ok(None);
                };
                self.frame_end = 4 + protocol::frame_len(prefix)?;
            }
        }
        self.copy(self.frame_end);
        if self.frame.len() != self.frame_end {
            return Ok(None);
        }
        let message = Self::decode(&self.frame);
        self.frame.clear();
        self.frame_end = 0;
        message.map(Some)
    }

    fn decode(frame: &[u8]) -> io::Result<Message> {
        let message = Message::decode(frame)?;
        if bench_stats::ENABLED
            && let Message::Output { bytes, .. } = &message
        {
            bench_stats::OUTPUT.record(bytes.len() as isize);
        }
        Ok(message)
    }

    fn copy(&mut self, end: usize) {
        let len = (end - self.frame.len()).min(self.end - self.pos);
        self.frame
            .extend_from_slice(&self.buf[self.pos..self.pos + len]);
        self.pos += len;
    }
}
