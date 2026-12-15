use super::poll::Queue;
use crate::{
    protocol::{ErrorCode, Exit, MAX_DATA, Size, Uuid},
    pty::{self, Closing, Pty},
    ring::Ring,
};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

const WRITE_LIMIT: usize = 8 * 1024 * 1024;
const REAP_RETRY: Duration = Duration::from_millis(1);
const CLOSE_LINGER: Duration = Duration::from_secs(1);
pub(super) const OUTPUT_INTERVAL: Duration = Duration::from_millis(1);

pub(super) struct Session {
    pub id: usize,
    pub pty: Pty,
    pub size: Size,
    pub ring: Ring,
    pub burst_start: u64,
    pub restore: Option<(u64, Vec<u8>)>,
    pub owner: Option<usize>,
    pub exit: Option<Exit>,
    pub retire_at: Option<Instant>,
    pub read_ready: bool,
    pub write_ready: bool,
    #[cfg(test)]
    pub fail_after_read: bool,
    #[cfg(test)]
    pub sample_read: Option<Box<dyn FnMut(Instant) + Send>>,
    eof: bool,
    last_read: Option<Instant>,
    read_paused: bool,
    root_exit: Option<Exit>,
    reap_due: Option<Instant>,
    reap_retry: Duration,
    close_grace: Duration,
    closing: Option<Closing>,
    close_due: Option<Instant>,
    writes: VecDeque<(usize, Vec<u8>)>,
    written: usize,
    pending: usize,
    watching_write: bool,
}

#[derive(Default)]
pub(super) struct Progress {
    pub deadline: Option<Instant>,
    pub flushed: HashMap<usize, u32>,
}

impl Session {
    pub fn new(
        id: usize,
        pty: Pty,
        size: Size,
        queue: &Queue,
        close_grace: Duration,
        ring_capacity: usize,
        reap_only: &mut Vec<libc::pid_t>,
    ) -> io::Result<Self> {
        let watch_master = pty
            .master()
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
            .and_then(|master| {
                queue.watch(master as usize, id, libc::EVFILT_READ, libc::EV_ADD, 0)
            });
        if let Err(error) = watch_master {
            pty.discard_unregistered(reap_only);
            return Err(error);
        }
        let mut s = Self {
            id,
            pty,
            size,
            ring: Ring::new(ring_capacity),
            burst_start: 0,
            restore: None,
            owner: None,
            exit: None,
            retire_at: None,
            read_ready: false,
            write_ready: false,
            #[cfg(test)]
            fail_after_read: false,
            #[cfg(test)]
            sample_read: None,
            eof: false,
            last_read: None,
            read_paused: false,
            root_exit: None,
            reap_due: None,
            reap_retry: REAP_RETRY,
            close_grace,
            closing: None,
            close_due: None,
            writes: VecDeque::new(),
            written: 0,
            pending: 0,
            watching_write: false,
        };
        if let Err(error) = queue.watch(
            s.pty.pid() as usize,
            id,
            libc::EVFILT_PROC,
            libc::EV_ADD | libc::EV_ONESHOT,
            libc::NOTE_EXIT,
        ) {
            if error.raw_os_error() != Some(libc::ESRCH) {
                s.pty.discard_unregistered(reap_only);
                return Err(error);
            }
            // Short-lived commands may have exited before registration.
            s.note_exit(Instant::now());
        }
        Ok(s)
    }

    pub fn root_reaped(&self) -> bool {
        self.root_exit.is_some()
    }

    pub(super) fn record_output(&mut self, bytes: &[u8], now: Instant) -> io::Result<()> {
        let start = self.ring.tail();
        self.ring.push(bytes)?;
        if self
            .last_read
            .is_none_or(|last| now - last >= OUTPUT_INTERVAL)
        {
            self.burst_start = start;
        }
        self.last_read = Some(now);
        Ok(())
    }

    pub fn alive(&mut self) -> bool {
        // A pending close can still be retrying an incomplete process scan,
        // even after the root group has gone.
        self.close_due.is_some()
            || if self.exit.is_some() && !self.is_closing() {
                !self.can_release()
            } else {
                self.root_group_alive()
            }
    }

    fn root_group_alive(&mut self) -> bool {
        !self.root_reaped() || self.pty.signal_group(0)
    }

    pub fn start_close(&mut self, now: Instant) {
        if self.closing.is_none() {
            let closing = Closing::start(&mut self.pty, now, self.close_grace);
            self.close_due = Some(closing.due());
            self.closing = Some(closing);
            self.clear_writes();
        }
    }

    #[cfg(test)]
    pub(super) fn expire_close(&mut self, now: Instant) {
        self.closing = Some(Closing::expired(now));
        self.close_due = Some(now);
    }

    pub fn is_closing(&self) -> bool {
        // The close state remains set through the final output's retention window.
        self.closing.is_some()
    }

    pub fn running(&self) -> bool {
        !self.is_closing() && self.root_exit.is_none() && !self.eof
    }

    /// The root may have exited before a final writer on the slave.
    /// This never starts Closing or sends a termination signal.
    pub fn can_release(&mut self) -> bool {
        self.exit.is_some() && !self.is_closing() && self.eof && self.pty.group_empty()
    }

    pub fn snapshot(&mut self, uuid: Uuid) -> crate::protocol::Session {
        crate::protocol::Session {
            uuid,
            pid: self.pty.pid(),
            size: self.size,
            head: self.ring.head(),
            tail: self.ring.tail(),
            exit: self.exit,
            group_alive: self.alive(),
        }
    }

    pub fn queue_input(&mut self, client: usize, bytes: Vec<u8>) -> Result<(), ErrorCode> {
        if !self.running() {
            return Err(ErrorCode::NotRunning);
        }
        if self.owner != Some(client) {
            return Err(ErrorCode::Busy);
        }
        if bytes.len() > WRITE_LIMIT - self.pending {
            return Err(ErrorCode::QueueFull);
        }
        if !bytes.is_empty() {
            self.pending += bytes.len();
            // Merge small requests from the same sender without turning every
            // keystroke into an allocation for as long as the PTY is blocked.
            if let Some((_, last)) = self
                .writes
                .back_mut()
                .filter(|(sender, last)| *sender == client && last.len() + bytes.len() <= MAX_DATA)
            {
                last.extend(bytes);
            } else {
                self.writes.push_back((client, bytes));
            }
        }
        Ok(())
    }

    pub fn note_exit(&mut self, now: Instant) {
        if self.root_exit.is_none() {
            self.reap_due = Some(now);
        }
    }

    fn reap(&mut self, now: Instant) {
        self.root_exit = self.pty.reap().map(|exit| match exit {
            pty::Exit::Code(code) => Exit::Code(code),
            pty::Exit::Signal(signal) => Exit::Signal(signal),
            pty::Exit::Unknown => Exit::Unknown,
        });
        if self.root_exit.is_none() {
            // NOTE_EXIT can precede the waitable state.
            self.reap_due = Some(now + self.reap_retry);
            self.reap_retry = (self.reap_retry * 2).min(Duration::from_millis(100));
        } else {
            self.reap_due = None;
            self.clear_writes();
        }
    }

    pub fn pause_read_at(&self) -> u64 {
        (512 * 1024).min(self.ring.capacity() / 2) as u64
    }

    pub fn read_can_resume(&self, next: impl FnOnce() -> Option<u64>) -> bool {
        self.read_paused
            && self
                .throttled_backlog(next())
                .is_none_or(|backlog| backlog < self.pause_read_at() / 2)
    }

    fn throttled_backlog(&self, next: Option<u64>) -> Option<u64> {
        // NOTE_EXIT/reap and the final drain must work even if nobody is
        // reading the socket. After that, an inherited slave is throttled again.
        if self.is_closing()
            || (self.exit.is_none() && (self.root_reaped() || self.reap_due.is_some()))
        {
            None
        } else {
            next.map(|next| self.ring.tail().saturating_sub(next))
        }
    }

    pub fn service(
        &mut self,
        queue: &Queue,
        buf: &mut [u8],
        now: Instant,
        next: Option<u64>,
    ) -> io::Result<Progress> {
        if self.reap_due.is_some_and(|due| now >= due) {
            self.reap(now);
        }
        if let Some(closing) = &mut self.closing
            && self.close_due.is_some_and(|due| now >= due)
        {
            self.close_due = closing.advance(&mut self.pty, now, self.close_grace);
            if self.close_due.is_none() && self.root_exit.is_none() && self.reap_due.is_none() {
                self.reap_due = Some(now);
            }
        }
        if self.pty.cleanup_abandoned() && !self.root_reaped() {
            self.reap(now);
            if !self.root_reaped() {
                // Detach without claiming the root exited, and let the
                // server reap it if it exits later.
                self.pty.close_master();
                self.retire_at = Some(now);
                return Ok(Progress::default());
            }
        }
        let finished_close =
            self.closing.is_some() && self.close_due.is_none() && self.root_exit.is_some();
        if finished_close {
            self.retire_at.get_or_insert(now + CLOSE_LINGER);
        }
        let finishing_exit = self.root_exit.is_some() && self.exit.is_none();
        let mut progress = Progress::default();
        let read_ready = std::mem::take(&mut self.read_ready);
        let write_ready = std::mem::take(&mut self.write_ready);
        if let Some(master) = self.pty.master() {
            if !self.eof {
                let backlog = self.throttled_backlog(next);
                let pause_at = self.pause_read_at();
                let threshold = if self.read_paused {
                    pause_at / 2
                } else {
                    pause_at
                };
                let pause = backlog.is_some_and(|backlog| backlog >= threshold);
                let resumed = self.read_paused && !pause;
                self.pause_read(queue, master, pause)?;
                if !pause && (resumed || read_ready || finishing_exit || finished_close) {
                    let limit = backlog.map_or(buf.len(), |backlog| {
                        buf.len().min((pause_at - backlog) as usize)
                    });
                    let (n, drained, eof) = read(master, &mut buf[..limit])?;
                    if n != 0 {
                        let read_at = Instant::now();
                        #[cfg(test)]
                        if let Some(sample) = &mut self.sample_read {
                            sample(read_at);
                        }
                        self.record_output(&buf[..n], read_at)?;
                    }
                    if !eof && backlog.is_some_and(|backlog| backlog + n as u64 >= pause_at) {
                        self.pause_read(queue, master, true)?;
                    }
                    #[cfg(test)]
                    if n != 0 && std::mem::take(&mut self.fail_after_read) {
                        return Err(io::Error::from_raw_os_error(libc::EBADF));
                    }
                    if eof {
                        self.eof = true;
                        self.clear_writes();
                        queue.watch(
                            master as usize,
                            self.id,
                            libc::EVFILT_READ,
                            libc::EV_DELETE,
                            0,
                        )?;
                    }
                    if drained {
                        if finishing_exit {
                            self.exit = self.root_exit;
                        }
                        if finished_close {
                            // The groups have gone and all available output is in
                            // the ring. Do not keep reading a slave retained by a
                            // process outside the tracked groups.
                            self.eof = true;
                        }
                    } else if finishing_exit || finished_close {
                        // Exactly one read budget this round; probe again even if
                        // the slave is still open and kqueue has no more bytes.
                        progress.deadline = Some(now);
                    }
                }
            }
            if self.eof && self.root_exit.is_some() {
                self.pty.close_master();
                self.watching_write = false;
            } else {
                if write_ready {
                    self.flush(master, &mut progress.flushed)?;
                }
                self.watch_write(queue, master)?;
            }
        }
        if self.eof && finishing_exit {
            self.exit = self.root_exit;
        }
        progress.deadline = [progress.deadline, self.reap_due, self.close_due]
            .into_iter()
            .flatten()
            .min();
        Ok(progress)
    }

    fn pause_read(&mut self, queue: &Queue, fd: RawFd, pause: bool) -> io::Result<()> {
        if self.read_paused != pause {
            queue.watch(
                fd as usize,
                self.id,
                libc::EVFILT_READ,
                if pause {
                    libc::EV_DISABLE
                } else {
                    libc::EV_ENABLE
                },
                0,
            )?;
            self.read_paused = pause;
        }
        Ok(())
    }

    fn watch_write(&mut self, queue: &Queue, fd: RawFd) -> io::Result<()> {
        let watch = self.pending > 0;
        if self.watching_write != watch {
            queue.watch(
                fd as usize,
                self.id,
                libc::EVFILT_WRITE,
                if watch { libc::EV_ADD } else { libc::EV_DELETE },
                0,
            )?;
            self.watching_write = watch;
        }
        Ok(())
    }

    pub fn fail_transport(&mut self, now: Instant) {
        // An unusable PTY is torn down just like an explicit Close, including
        // its extra groups. A normal agent exit only reaps the root.
        self.start_close(now);
        self.pty.close_master();
        self.eof = true;
        self.read_paused = false;
        self.watching_write = false;
    }

    fn clear_writes(&mut self) {
        self.writes.clear();
        self.pending = 0;
        self.written = 0;
    }

    fn flush(&mut self, master: RawFd, flushed: &mut HashMap<usize, u32>) -> io::Result<()> {
        let mut budget = MAX_DATA;
        while let Some((client, bytes)) = self.writes.front().filter(|_| budget > 0) {
            let bytes = bytes
                .get(self.written..)
                .ok_or(io::ErrorKind::InvalidData)?;
            // SAFETY: live nonblocking master and initialized bytes.
            let n = unsafe { libc::write(master, bytes.as_ptr().cast(), bytes.len().min(budget)) };
            if n == 0 {
                break;
            } else if n < 0 {
                let error = io::Error::last_os_error();
                match error.kind() {
                    io::ErrorKind::Interrupted => continue,
                    io::ErrorKind::WouldBlock => break,
                    _ if error.raw_os_error() == Some(libc::EIO) => {
                        self.clear_writes();
                        break;
                    }
                    _ => return Err(error),
                }
            }
            let n = n as usize;
            *flushed.entry(*client).or_default() += n as u32;
            budget -= n;
            self.pending -= n;
            self.written += n;
            if n == bytes.len() {
                self.writes.pop_front();
                self.written = 0;
            }
        }
        Ok(())
    }
}

fn read(master: RawFd, buf: &mut [u8]) -> io::Result<(usize, bool, bool)> {
    let mut total = 0;
    while total < buf.len() {
        // total < buf.len(), and read can advance by at most remaining.len().
        let remaining = &mut buf[total..];
        // SAFETY: live nonblocking master and writable memory up to remaining.len().
        let n = unsafe { libc::read(master, remaining.as_mut_ptr().cast(), remaining.len()) };
        crate::bench_stats::PTY_READ.record(n);
        if n > 0 {
            total += n as usize;
        } else if n == 0 {
            return Ok((total, true, true));
        } else {
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => return Ok((total, true, false)),
                _ if error.raw_os_error() == Some(libc::EIO) => return Ok((total, true, true)),
                _ => return Err(error),
            }
        }
    }
    Ok((total, false, false))
}

pub(super) fn pty_size(size: Size) -> pty::Size {
    pty::Size {
        cols: size.cols,
        rows: size.rows,
        cell_w: size.cell_w,
        cell_h: size.cell_h,
    }
}
