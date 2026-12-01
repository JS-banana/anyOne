//! Local PTY transport: readiness, byte transfer, and child cleanup.
use super::{RootExit, Session};
use crate::io::{
    IO_BUDGET,
    kqueue::{Queue, event},
    runtime::{Error, Shared},
};
use crate::pty::{CLOSE_GRACE, Closing, Pty};
use std::io;
use std::time::{Duration, Instant};

const REAP_RETRY: Duration = Duration::from_millis(1);

impl Session {
    pub(in crate::io) fn queue_write(
        &mut self,
        shared: &Shared,
        id: u64,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        if !bytes.is_empty() {
            self.writes.push_back(bytes);
            if self.watch_writes(&shared.queue, id).is_err() {
                self.fail(shared, id);
                return Err(Error::System);
            }
        }
        Ok(())
    }

    pub(super) fn watch_writes(&mut self, queue: &Queue, id: u64) -> io::Result<()> {
        let enable = !self.writes.is_empty();
        if self.write_enabled != enable {
            if let Some(fd) = self.pty.as_ref().and_then(Pty::master) {
                queue.change(event(
                    fd as usize,
                    libc::EVFILT_WRITE,
                    if enable {
                        libc::EV_ADD
                    } else {
                        libc::EV_DELETE
                    },
                    0,
                    0,
                    id,
                ))?;
            }
            self.write_enabled = enable;
        }
        Ok(())
    }

    pub(in crate::io) fn read(
        &mut self,
        shared: &Shared,
        id: u64,
        buf: &mut [u8],
    ) -> io::Result<()> {
        let Some(pty) = self.pty.as_ref().filter(|_| !self.eof) else {
            return Ok(());
        };
        let Some(fd) = pty.master() else {
            return Ok(());
        };
        self.read_drained = false;
        let mut total = 0;
        let outcome = loop {
            if total == buf.len() {
                break Ok(());
            }
            let remaining = &mut buf[total..];
            // SAFETY: live nonblocking master; only the initialized prefix is fed to VT.
            let n = unsafe { libc::read(fd, remaining.as_mut_ptr().cast(), remaining.len()) };
            if n > 0 {
                total += n as usize;
                continue;
            }
            if n < 0 {
                let error = io::Error::last_os_error();
                match error.kind() {
                    io::ErrorKind::Interrupted => continue,
                    io::ErrorKind::WouldBlock => {
                        self.read_drained = true;
                        break Ok(());
                    }
                    _ if error.raw_os_error() == Some(libc::EIO) => (), // PTY hangup
                    _ => break Err(error),
                }
            }
            self.eof = true;
            break Ok(());
        };
        if total != 0 {
            let effects = self.feed(&buf[..total]);
            self.apply_effects(shared, id, effects, true);
        }
        outcome?;
        if self.eof {
            shared.queue.change(event(
                fd as usize,
                libc::EVFILT_READ,
                libc::EV_DELETE,
                0,
                0,
                id,
            ))?;
            self.end_writes(shared, id);
            self.watch_writes(&shared.queue, id)?;
            self.pty.as_mut().unwrap().signal_group(0);
            if self.closing.is_some() {
                self.close_due = Some(Instant::now());
            }
        }
        Ok(())
    }

    pub(in crate::io) fn flush(&mut self, shared: &Shared, id: u64) -> io::Result<()> {
        let Some(fd) = self.pty.as_ref().and_then(Pty::master) else {
            return Ok(());
        };
        let mut budget = IO_BUDGET;
        while let Some(chunk) = self.writes.front().filter(|_| budget > 0) {
            let tail = &chunk[self.write_offset..];
            // SAFETY: tail is live and the master is nonblocking.
            let n = unsafe { libc::write(fd, tail.as_ptr().cast(), tail.len().min(budget)) };
            if n <= 0 {
                let error = io::Error::last_os_error();
                match (n, error.kind()) {
                    (-1, io::ErrorKind::Interrupted) => continue,
                    (-1, io::ErrorKind::WouldBlock) | (0, _) => break,
                    _ if error.raw_os_error() == Some(libc::EIO) => {
                        self.end_writes(shared, id);
                        break;
                    }
                    _ => return Err(error),
                }
            }
            let n = n as usize;
            budget -= n;
            self.write_offset += n;
            if self.write_offset == chunk.len() {
                self.writes.pop_front();
                self.write_offset = 0;
            }
        }
        if !self.write_closed
            && let Some(access) = shared.inbox.lock().unwrap().sessions.get_mut(&id)
        {
            access.pending -= IO_BUDGET - budget;
        }
        self.watch_writes(&shared.queue, id)
    }

    fn start_close(&mut self, shared: &Shared, id: u64) {
        if self.closing.is_none() {
            let now = Instant::now();
            let Some(pty) = self.pty.as_mut() else {
                return;
            };
            self.closing = Some(Closing::start(pty, now, CLOSE_GRACE));
            self.close_due = Some(now);
            self.dirty_due = None;
            self.hold_due = None;
            self.end_writes(shared, id);
        }
    }

    pub(in crate::io) fn begin_close(&mut self, shared: &Shared, id: u64) {
        self.start_close(shared, id);
        if self.watch_writes(&shared.queue, id).is_err() {
            self.fail(shared, id);
        }
    }

    pub(in crate::io) fn fail(&mut self, shared: &Shared, id: u64) {
        if self.summary.io_error {
            return;
        }
        self.summary.io_error = true;
        // If a retained transport fails after natural exit, allow one last
        // diagnostic summary, still obeying the summary rate limit.
        self.final_sent = false;
        self.summary_pending |= self.summary.exit.is_some();
        {
            let mut inbox = shared.inbox.lock().unwrap();
            inbox.sessions.remove(&id);
            inbox.render_borrows.remove(&id);
        }
        self.start_close(shared, id);
        // Do not depend on a failed fd/watch for cleanup. Dropping the master
        // removes its filters; the PROC watch (or timed reap) stays active.
        if let Some(pty) = &mut self.pty {
            pty.close_master();
        }
        self.eof = true;
        self.write_enabled = false;
    }

    pub(in crate::io) fn try_reap(&mut self, now: Instant) {
        if matches!(self.root_exit, RootExit::Exited(_)) {
            return;
        }
        let Some(pty) = &mut self.pty else {
            return;
        };
        if let Some(exit) = pty.reap() {
            self.root_exit = RootExit::Exited(exit);
            self.read_drained = false;
            if self.closing.is_some() {
                self.close_due = Some(now);
            }
        } else {
            // NOTE_EXIT may precede the waitable state. A failed PROC watch
            // also uses this fallback, with backoff while closing the group.
            let delay = match self.root_exit {
                RootExit::ReapAfter { delay, .. } => (delay * 2).min(Duration::from_millis(100)),
                _ => REAP_RETRY,
            };
            self.root_exit = RootExit::ReapAfter {
                due: now + delay,
                delay,
            };
        }
    }

    pub(in crate::io) fn needs_drain(&self) -> bool {
        !self.eof
            && !self.read_drained
            && matches!(self.root_exit, RootExit::Exited(_))
            && (self.summary.exit.is_none() || (self.closing.is_some() && self.close_due.is_none()))
    }
}
