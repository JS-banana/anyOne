use crate::bench_stats;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::time::Instant;

pub(super) const USER: usize = 1;

pub(super) struct Queue(OwnedFd);

impl Queue {
    pub fn new() -> io::Result<Self> {
        // SAFETY: kqueue has no parameters and returns a fresh fd on success.
        let fd = cvt(unsafe { libc::kqueue() })?;
        // SAFETY: fd is freshly owned and has no other owner.
        let queue = Self(unsafe { OwnedFd::from_raw_fd(fd) });
        // SAFETY: fd is live; F_SETFD takes an integer flag.
        cvt(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) })?;
        queue.watch(USER, 0, libc::EVFILT_USER, libc::EV_ADD | libc::EV_CLEAR, 0)?;
        Ok(queue)
    }

    pub fn watch(
        &self,
        ident: usize,
        id: usize,
        filter: i16,
        flags: u16,
        notes: u32,
    ) -> io::Result<()> {
        let change = libc::kevent {
            ident,
            filter,
            flags,
            fflags: notes,
            data: 0,
            udata: ptr::without_provenance_mut(id),
        };
        retry(|| {
            bench_stats::change();
            // SAFETY: valid queue, one initialized change and no event buffer.
            cvt(unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    &change,
                    1,
                    ptr::null_mut(),
                    0,
                    ptr::null(),
                )
            })
        })?;
        Ok(())
    }

    pub fn wake(&self) -> io::Result<()> {
        self.watch(USER, 0, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER)
    }

    pub fn wait<'a>(
        &self,
        events: &'a mut [MaybeUninit<libc::kevent>],
        deadline: Option<Instant>,
    ) -> io::Result<&'a [libc::kevent]> {
        let n = retry(|| {
            let delay = deadline.map(|due| due.saturating_duration_since(Instant::now()));
            let timeout = delay.map(|delay| libc::timespec {
                tv_sec: delay.as_secs() as libc::time_t,
                tv_nsec: delay.subsec_nanos().into(),
            });
            // SAFETY: events provides storage for the indicated number of events;
            // the timeout points to a live timespec or is null for an idle wait.
            let result = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    ptr::null(),
                    0,
                    events.as_mut_ptr().cast(),
                    events.len() as i32,
                    timeout.as_ref().map_or(ptr::null(), ptr::from_ref),
                )
            };
            bench_stats::wait(result, delay.is_none_or(|delay| !delay.is_zero()));
            cvt(result)
        })?;
        // SAFETY: kevent initialized precisely the first n elements.
        Ok(unsafe { std::slice::from_raw_parts(events.as_ptr().cast(), n as usize) })
    }
}

pub(super) fn cvt(n: libc::c_int) -> io::Result<libc::c_int> {
    if n == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n)
    }
}

pub(super) fn retry<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match f() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}
