use anyoned::bench_stats;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::time::{Duration, Instant};

const USER: usize = 1;
const TIMER: usize = 1;

pub(super) struct Queue {
    fd: OwnedFd,
    #[cfg(test)]
    fail_add: std::sync::Mutex<Option<(u64, i16)>>,
}

pub(super) fn event(
    ident: usize,
    filter: i16,
    flags: u16,
    fflags: u32,
    data: isize,
    id: u64,
) -> libc::kevent {
    libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data,
        udata: ptr::without_provenance_mut(id as usize),
    }
}

impl Queue {
    pub fn new() -> io::Result<Self> {
        // SAFETY: on success kqueue returns a fresh owned descriptor.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let queue = Self {
            // SAFETY: kqueue succeeded; fd is fresh and this is its sole owner.
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
            #[cfg(test)]
            fail_add: Default::default(),
        };
        // SAFETY: live fd and F_SETFD takes an integer flag.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        queue.change(event(
            USER,
            libc::EVFILT_USER,
            libc::EV_ADD | libc::EV_CLEAR,
            0,
            0,
            0,
        ))?;
        Ok(queue)
    }

    #[cfg(test)]
    pub fn fail_next_add(&self, id: u64, filter: i16) {
        *self.fail_add.lock().unwrap() = Some((id, filter));
    }

    pub fn change(&self, event: libc::kevent) -> io::Result<()> {
        #[cfg(test)]
        if event.flags & libc::EV_ADD != 0 {
            let mut target = self.fail_add.lock().unwrap();
            if *target == Some((event.udata.addr() as u64, event.filter)) {
                *target = None;
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
        }
        loop {
            bench_stats::change();
            // SAFETY: submit one initialized change without an event output buffer.
            let res = unsafe {
                libc::kevent(
                    self.fd.as_raw_fd(),
                    &event,
                    1,
                    ptr::null_mut(),
                    0,
                    ptr::null(),
                )
            };
            if res >= 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    pub fn wake(&self) -> io::Result<()> {
        self.change(event(USER, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER, 0, 0))
    }

    pub fn timer(&self, due: Option<(Instant, bool)>) -> io::Result<()> {
        let change = match due {
            Some((due, precise)) => {
                let delay = due
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_nanos(1));
                let flags = libc::NOTE_NSECONDS | if precise { libc::NOTE_CRITICAL } else { 0 };
                event(
                    TIMER,
                    libc::EVFILT_TIMER,
                    libc::EV_ADD | libc::EV_ONESHOT,
                    flags,
                    delay.as_nanos() as isize,
                    0,
                )
            }
            None => event(TIMER, libc::EVFILT_TIMER, libc::EV_DELETE, 0, 0, 0),
        };
        self.change(change).or_else(|error| {
            // The previous one-shot may have already expired.
            if due.is_none() && error.raw_os_error() == Some(libc::ENOENT) {
                Ok(())
            } else {
                Err(error)
            }
        })
    }

    pub fn wait<'a>(
        &self,
        buf: &'a mut [MaybeUninit<libc::kevent>],
        has_local_work: bool,
    ) -> io::Result<&'a [libc::kevent]> {
        let zero = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let timeout = if has_local_work {
            &zero as *const _
        } else {
            ptr::null()
        };
        loop {
            // SAFETY: buf can hold the events; timeout is either NULL for an
            // idle wait or a live zero timespec while the driver has work.
            let res = unsafe {
                libc::kevent(
                    self.fd.as_raw_fd(),
                    ptr::null(),
                    0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as i32,
                    timeout,
                )
            };
            bench_stats::wait(res, !has_local_work);
            if res >= 0 {
                // SAFETY: kevent initialized exactly res elements.
                return Ok(unsafe {
                    std::slice::from_raw_parts(buf.as_ptr().cast(), res as usize)
                });
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}
