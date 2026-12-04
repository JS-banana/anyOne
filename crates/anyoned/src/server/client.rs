use super::poll::retry;
use super::session::{OUTPUT_INTERVAL, Session};
use crate::protocol::{self, MAX_DATA, MAX_FRAME, Message, OUTPUT_HEADER, Request, Uuid};
use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Instant;

pub(super) const CONTROL_LIMIT: usize = MAX_FRAME + 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Handshake {
    Pending,
    Compatible,
    Incompatible,
}

#[derive(Default)]
pub(super) struct Receiver {
    bytes: Vec<u8>,
    end: usize,
}

impl Receiver {
    pub fn next(&mut self, input: &mut &[u8]) -> io::Result<Option<Request>> {
        if self.end == 0 {
            self.copy(input, 4);
            let Ok(prefix) = self.bytes.as_slice().try_into() else {
                return Ok(None);
            };
            self.end = 4 + protocol::frame_len(prefix)?;
        }
        self.copy(input, self.end);
        if self.bytes.len() != self.end {
            return Ok(None);
        }
        let request = Request::decode(&self.bytes);
        self.bytes.clear();
        self.end = 0;
        Ok(Some(request?))
    }

    fn copy(&mut self, input: &mut &[u8], end: usize) {
        // Each call appends at most the remaining header/body length, and
        // packet completion clears bytes before starting the next header.
        let n = (end - self.bytes.len()).min(input.len());
        let (bytes, rest) = input.split_at(n);
        self.bytes.extend_from_slice(bytes);
        *input = rest;
    }
}

pub(super) struct Cursor {
    pub uuid: Uuid,
    pub next: u64,
    pub exit_sent: bool,
    last_output: Option<Instant>,
}

impl Cursor {
    fn send_at(&self, session: &Session, now: Instant) -> Option<Instant> {
        let tail = session.ring.tail();
        if self.next == tail {
            return (!self.exit_sent && session.exit.is_some()).then_some(now);
        }
        if self.next < session.ring.head()
            || self.next <= session.burst_start
            || tail.saturating_sub(self.next) >= (MAX_DATA as u64).min(session.pause_read_at())
            || (session.exit.is_some() && !self.exit_sent)
            || session.is_closing()
        {
            return Some(now);
        }
        // The read-side burst boundary keeps the leading edge immediate.
        // During a burst, anchor the tail deadline to the last frame so
        // additional PTY reads cannot keep postponing it.
        Some(
            self.last_output
                .map_or(now, |last| now.max(last + OUTPUT_INTERVAL)),
        )
    }
}

pub(super) struct Client {
    pub socket: UnixStream,
    pub receiver: Receiver,
    pub handshake: Handshake,
    pub cursors: VecDeque<Cursor>,
    pub watching_write: bool,
    pub broken: bool,
    control: VecDeque<Vec<u8>>,
    control_bytes: usize,
    control_pos: usize,
    output: Vec<u8>,
    output_pos: usize,
    in_flight: Option<(Uuid, bool)>, // Session and whether this is its Exit frame.
}

impl Client {
    pub fn new(socket: UnixStream) -> Self {
        Self {
            socket,
            receiver: Receiver::default(),
            handshake: Handshake::Pending,
            cursors: VecDeque::new(),
            watching_write: false,
            broken: false,
            control: VecDeque::new(),
            control_bytes: 0,
            control_pos: 0,
            output: Vec::new(),
            output_pos: 0,
            in_flight: None,
        }
    }

    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        retry(|| {
            let result = self.socket.read(buf);
            crate::bench_stats::SOCKET_READ.record(result.as_ref().map_or(-1, |&n| n as isize));
            result
        })
    }

    pub fn attach(&mut self, uuid: Uuid, next: u64) {
        self.detach(uuid);
        self.cursors.push_back(Cursor {
            uuid,
            next,
            exit_sent: false,
            last_output: None,
        });
    }

    pub fn detach(&mut self, uuid: Uuid) {
        self.cursors.retain(|cursor| cursor.uuid != uuid);
        if self.transmitting(uuid) {
            // Finish the actual frame before sending any control frames, but
            // never credit it to a new attachment of the same UUID.
            self.in_flight = None;
        }
    }

    pub fn transmitting(&self, uuid: Uuid) -> bool {
        self.in_flight.is_some_and(|(current, _)| current == uuid)
    }

    pub fn enqueue(&mut self, message: Message) {
        match message.encode() {
            Ok(bytes) => self.enqueue_encoded(bytes),
            Err(_) => self.broken = true,
        }
    }

    pub fn enqueue_encoded(&mut self, bytes: Vec<u8>) {
        if bytes.len() > CONTROL_LIMIT - self.control_bytes {
            self.broken = true;
        } else if !self.broken {
            self.control_bytes += bytes.len();
            self.control.push_back(bytes);
        }
    }

    pub fn has_control(&self) -> bool {
        !self.control.is_empty()
    }

    pub fn send_at(&self, sessions: &BTreeMap<Uuid, Session>, now: Instant) -> Option<Instant> {
        if !self.control.is_empty() || !self.output.is_empty() {
            return Some(now);
        }
        let mut next = None;
        for cursor in &self.cursors {
            if let Some(due) = sessions
                .get(&cursor.uuid)
                .map_or(Some(now), |session| cursor.send_at(session, now))
            {
                if due == now {
                    return Some(now);
                }
                next = Some(next.map_or(due, |current: Instant| current.min(due)));
            }
        }
        next
    }

    pub fn send(
        &mut self,
        id: usize,
        sessions: &mut BTreeMap<Uuid, Session>,
        now: Instant,
    ) -> io::Result<()> {
        let mut budget = MAX_DATA + OUTPUT_HEADER;
        while budget > 0 {
            if !self.output.is_empty() {
                if !write(
                    &mut self.socket,
                    &self.output,
                    &mut self.output_pos,
                    &mut budget,
                )? {
                    break;
                }
                self.output.clear();
                self.output_pos = 0;
                if let Some((uuid, true)) = self.in_flight.take()
                    && let Some(cursor) = self.cursors.iter_mut().find(|c| c.uuid == uuid)
                {
                    cursor.exit_sent = true;
                }
            } else if let Some(bytes) = self.control.front() {
                if !write(&mut self.socket, bytes, &mut self.control_pos, &mut budget)? {
                    break;
                }
                self.control_bytes -= bytes.len();
                self.control.pop_front();
                self.control_pos = 0;
            } else if !self.stage_next(id, sessions, now) {
                break;
            }
        }
        Ok(())
    }

    fn stage_next(
        &mut self,
        id: usize,
        sessions: &mut BTreeMap<Uuid, Session>,
        now: Instant,
    ) -> bool {
        for _ in 0..self.cursors.len() {
            let Some(mut cursor) = self.cursors.pop_front() else {
                break;
            };
            let Some(s) = sessions.get_mut(&cursor.uuid) else {
                self.enqueue(Message::Detached { uuid: cursor.uuid });
                return true;
            };
            if cursor.send_at(s, now) != Some(now) {
                self.cursors.push_back(cursor);
                continue;
            }
            let ready = if cursor.next != s.ring.tail() {
                // Defend the wire cursor even if the service-side lag check
                // did not run for this attachment.
                let Some((a, b)) = s.ring.slices(cursor.next, MAX_DATA) else {
                    if s.owner == Some(id) {
                        s.owner = None;
                    }
                    self.enqueue(Message::Lagged {
                        uuid: cursor.uuid,
                        at: cursor.next,
                    });
                    return true;
                };
                if protocol::output_into(&mut self.output, cursor.uuid, cursor.next, a, b).is_err()
                {
                    // Ring::slices bounds this frame, but never panic or send
                    // a bad frame if the codec rejects it.
                    self.cursors.push_back(cursor);
                    self.broken = true;
                    return false;
                }
                cursor.next += (a.len() + b.len()) as u64;
                cursor.last_output = Some(now);
                crate::bench_stats::OUTPUT.record((a.len() + b.len()) as isize);
                self.in_flight = Some((cursor.uuid, false));
                true
            } else if let Some(exit) = s.exit.filter(|_| !cursor.exit_sent) {
                let frame = Message::Exit {
                    uuid: cursor.uuid,
                    exit,
                };
                let Ok(bytes) = frame.encode() else {
                    self.cursors.push_back(cursor);
                    self.broken = true;
                    return false;
                };
                self.output.extend_from_slice(&bytes);
                self.in_flight = Some((cursor.uuid, true));
                true
            } else {
                false
            };
            self.cursors.push_back(cursor);
            if ready {
                return true;
            }
        }
        false
    }
}

fn write(
    socket: &mut UnixStream,
    bytes: &[u8],
    pos: &mut usize,
    budget: &mut usize,
) -> io::Result<bool> {
    while *pos < bytes.len() && *budget > 0 {
        // The loop starts with pos < len, and clamps end to the same frame.
        let end = bytes.len().min(pos.saturating_add(*budget));
        match retry(|| {
            let result = socket.write(&bytes[*pos..end]);
            crate::bench_stats::SOCKET_WRITE.record(result.as_ref().map_or(-1, |&n| n as isize));
            result
        }) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                *pos += n;
                *budget -= n;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) => return Err(error),
        }
    }
    Ok(*pos == bytes.len())
}
