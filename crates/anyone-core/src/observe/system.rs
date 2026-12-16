//! System load from Mach and interface counters, sampled on the state thread.

use std::{ffi::c_int, mem, ptr, slice, time::Instant};

const CPU_STATES: usize = libc::CPU_STATE_MAX as usize;
type Ticks = [u32; CPU_STATES];

unsafe extern "C" {
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

#[derive(Default)]
pub(crate) struct SystemSample {
    pub cpu_percent: Option<f32>,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub network: Option<[u64; 2]>,
}

#[derive(Default)]
pub(crate) struct SystemSampler {
    previous_ticks: Vec<Ticks>,
    mem_total_bytes: u64,
    previous_network: Option<(Instant, Interfaces)>,
}

impl SystemSampler {
    pub fn reset_baselines(&mut self) {
        self.previous_ticks.clear();
        self.previous_network = None;
    }

    pub fn sample(&mut self) -> SystemSample {
        #[allow(deprecated)] // Use the existing libc bindings without a new dependency.
        // SAFETY: both calls return ports in this task. Only the host send
        // right is newly acquired and must be released.
        let (task, host) = unsafe { (libc::mach_task_self(), libc::mach_host_self()) };
        let ticks = processor_ticks(task, host, |ticks| {
            let percent = cpu_percent(&self.previous_ticks, ticks);
            self.previous_ticks.clear();
            self.previous_ticks.extend_from_slice(ticks);
            percent
        });
        if ticks.is_none() {
            self.previous_ticks.clear();
        }
        let mem_used_bytes = memory_used(host).unwrap_or(0);
        // SAFETY: release the host send right acquired above.
        unsafe { mach_port_deallocate(task, host) };
        if self.mem_total_bytes == 0 {
            self.mem_total_bytes = memory_total().unwrap_or(0);
        }
        let current = interface_counters().map(|links| (Instant::now(), links));
        let network = self
            .previous_network
            .as_ref()
            .zip(current.as_ref())
            .and_then(|((then, old), (now, new))| {
                network_rate(old, new, now.duration_since(*then).as_secs_f64())
            });
        self.previous_network = current;
        SystemSample {
            cpu_percent: ticks.flatten(),
            mem_used_bytes,
            mem_total_bytes: self.mem_total_bytes,
            network,
        }
    }
}

// Interface index, received and sent bytes. Count enN links once, not their
// loopback, bridge, VPN or peer-to-peer overlays. Never retain addresses.
type Interfaces = Vec<(u16, u64, u64)>;

fn interface_counters() -> Option<Interfaces> {
    let mut mib = [
        libc::CTL_NET,
        libc::PF_ROUTE,
        0,
        libc::AF_LINK,
        libc::NET_RT_IFLIST2,
        0,
    ];
    let mut len = 0usize;
    // SAFETY: query the size, then give sysctl a buffer of exactly that size.
    // An interface appearing between calls may invalidate this sample.
    let bytes = unsafe {
        if libc::sysctl(
            mib.as_mut_ptr(),
            6,
            ptr::null_mut(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
            || len == 0
            || len > 16 * 1024 * 1024
        {
            return None;
        }
        let mut buffer = vec![0u8; len];
        if libc::sysctl(
            mib.as_mut_ptr(),
            6,
            buffer.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        buffer
    };
    parse_interfaces(bytes.get(..len)?)
}

fn parse_interfaces(mut messages: &[u8]) -> Option<Interfaces> {
    let mut links = Vec::new();
    while !messages.is_empty() {
        let size = usize::from(u16::from_ne_bytes(messages.get(..2)?.try_into().ok()?));
        if size < 4 {
            return None;
        }
        let (msg, rest) = messages.split_at_checked(size)?;
        messages = rest;
        if c_int::from(msg[2]) != libc::RTM_VERSION || c_int::from(msg[3]) != libc::RTM_IFINFO2 {
            continue;
        }
        let (header, addr) = msg.split_at_checked(size_of::<libc::if_msghdr2>())?;
        // SAFETY: Darwin net/if.h defines the header using only integer fields.
        // Its full size was checked above and the message need not be aligned.
        let info = unsafe { header.as_ptr().cast::<libc::if_msghdr2>().read_unaligned() };
        // RTA_IFP alone puts the interface sockaddr immediately after if_msghdr2.
        if info.ifm_flags & libc::IFF_UP == 0 || info.ifm_addrs != 0x10 {
            continue;
        }
        let n = usize::from(*addr.get(mem::offset_of!(libc::sockaddr_dl, sdl_nlen))?);
        let name = addr
            .get(mem::offset_of!(libc::sockaddr_dl, sdl_data)..)?
            .get(..n)?;
        if name
            .strip_prefix(b"en")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.iter().all(u8::is_ascii_digit))
        {
            links.push((
                info.ifm_index,
                info.ifm_data.ifi_ibytes,
                info.ifm_data.ifi_obytes,
            ));
        }
    }
    Some(links)
}

fn network_rate(
    old: &[(u16, u64, u64)],
    new: &[(u16, u64, u64)],
    seconds: f64,
) -> Option<[u64; 2]> {
    if old.is_empty() || old.len() != new.len() || seconds <= 0.0 || seconds > 10.0 {
        return None;
    }
    let (mut down, mut up) = (0_u64, 0_u64);
    for (&(previous, rx, tx), &(current, received, sent)) in old.iter().zip(new) {
        if previous != current {
            return None;
        }
        down = down.checked_add(received.checked_sub(rx)?)?;
        up = up.checked_add(sent.checked_sub(tx)?)?;
    }
    Some([down, up].map(|bytes| (bytes as f64 / seconds).round() as u64))
}

fn processor_ticks<T>(
    task: libc::mach_port_t,
    host: libc::host_t,
    read: impl FnOnce(&[Ticks]) -> T,
) -> Option<T> {
    let (mut cores, mut info, mut count) = (0, ptr::null_mut(), 0);
    // SAFETY: on success Mach returns an out-of-line array of count integers,
    // with four CPU counters per processor for this flavor.
    let result = unsafe {
        libc::host_processor_info(
            host,
            libc::PROCESSOR_CPU_LOAD_INFO,
            &mut cores,
            &mut info,
            &mut count,
        )
    };
    if result != libc::KERN_SUCCESS || info.is_null() {
        return None;
    }
    struct Allocation {
        task: libc::mach_port_t,
        address: libc::vm_address_t,
        size: libc::vm_size_t,
    }
    impl Drop for Allocation {
        fn drop(&mut self) {
            // SAFETY: this is the original Mach address and length in bytes.
            unsafe { libc::vm_deallocate(self.task, self.address, self.size) };
        }
    }
    let _allocation = Allocation {
        task,
        address: info as libc::vm_address_t,
        size: count as usize * mem::size_of::<c_int>(),
    };
    if cores == 0 || count as usize != cores as usize * CPU_STATES {
        return None;
    }
    // SAFETY: CPU ticks are unsigned 32-bit counters in integer-sized slots.
    // The allocation stays live through the callback.
    Some(read(unsafe {
        slice::from_raw_parts(info.cast::<Ticks>(), cores as usize)
    }))
}

fn cpu_percent(previous: &[Ticks], current: &[Ticks]) -> Option<f32> {
    if previous.len() != current.len() {
        return None;
    }
    let mut busy = 0_u64;
    let mut idle = 0_u64;
    for (previous, current) in previous.iter().zip(current) {
        for (state, (&before, &after)) in previous.iter().zip(current).enumerate() {
            // A wrap or counter reset invalidates this interval. The next
            // sample uses the current counters as its new baseline.
            let delta = u64::from(after.checked_sub(before)?);
            if state == libc::CPU_STATE_IDLE as usize {
                idle += delta;
            } else {
                busy += delta;
            }
        }
    }
    let total = busy + idle;
    (total != 0).then(|| (100.0 * busy as f64 / total as f64) as f32)
}

fn memory_used(host: libc::host_t) -> Option<u64> {
    // Zero the tail because older kernels can return a shorter revision.
    // SAFETY: vm_statistics64 contains only integer fields.
    let mut stats: libc::vm_statistics64 = unsafe { mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: count is the capacity in integer slots; stats is writable.
    let status = unsafe {
        libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            (&mut stats as *mut libc::vm_statistics64).cast(),
            &mut count,
        )
    };
    let required = mem::offset_of!(libc::vm_statistics64, internal_page_count)
        + mem::size_of::<libc::natural_t>();
    if status != libc::KERN_SUCCESS || (count as usize) * mem::size_of::<c_int>() < required {
        return None;
    }
    // SAFETY: sysconf has no memory or ownership preconditions.
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
    Some(used_memory_bytes(
        stats.internal_page_count,
        stats.purgeable_count,
        stats.wire_count,
        stats.compressor_page_count,
        page_size,
    ))
}

fn used_memory_bytes(
    internal: u32,
    purgeable: u32,
    wire: u32,
    compressor: u32,
    page_size: u64,
) -> u64 {
    (u64::from(internal) + u64::from(wire) + u64::from(compressor))
        .saturating_sub(u64::from(purgeable))
        * page_size
}

fn memory_total() -> Option<u64> {
    let mut bytes = 0_u64;
    let mut size = mem::size_of_val(&bytes);
    // SAFETY: the name is NUL-terminated and the output is a writable u64.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut bytes as *mut u64).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == mem::size_of_val(&bytes)).then_some(bytes)
}

#[cfg(test)]
mod tests;
