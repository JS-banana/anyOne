//! System load from Mach counters, sampled on the state thread.

use std::{ffi::c_int, mem, ptr, slice};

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
}

#[derive(Default)]
pub(crate) struct SystemSampler {
    previous_ticks: Vec<Ticks>,
    mem_total_bytes: u64,
}

impl SystemSampler {
    pub fn reset_cpu(&mut self) {
        self.previous_ticks.clear();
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
            self.reset_cpu();
        }
        let mem_used_bytes = memory_used(host).unwrap_or(0);
        // SAFETY: release the host send right acquired above.
        unsafe { mach_port_deallocate(task, host) };
        if self.mem_total_bytes == 0 {
            self.mem_total_bytes = memory_total().unwrap_or(0);
        }
        SystemSample {
            cpu_percent: ticks.flatten(),
            mem_used_bytes,
            mem_total_bytes: self.mem_total_bytes,
        }
    }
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
