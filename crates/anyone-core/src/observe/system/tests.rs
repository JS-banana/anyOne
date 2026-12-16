use super::*;
use std::mem::MaybeUninit;

#[test]
fn network_rates_require_the_same_interfaces_and_monotonic_counters() {
    let before = vec![(2, 100, 50), (3, 10, 5)];
    let after = vec![(2, 500, 100), (3, 110, 10)];
    assert_eq!(network_rate(&before, &after, 2.5), Some([200, 22]));
    assert_eq!(network_rate(&before, &before, 2.0), Some([0, 0]));
    assert_eq!(network_rate(&after, &before, 2.0), None);
    assert_eq!(network_rate(&before, &after, 0.0), None);
    assert_eq!(network_rate(&before, &after, 61.0), None);
    assert_eq!(network_rate(&before, &[(3, 110, 10)], 2.0), None);
    assert_eq!(
        network_rate(&before, &[(5, 500, 100), (3, 110, 10)], 2.0),
        None
    );
}

#[test]
fn interface_table_ignores_virtual_links_and_rejects_truncation() {
    use libc::{if_msghdr2, sockaddr_dl};
    use std::mem::offset_of;
    let mut messages = Vec::new();
    for name in ["lo0", "en0", "bridge10", "utun2", "awdl0", "en10", "enx"] {
        let offset = size_of::<if_msghdr2>();
        let len = offset + offset_of!(sockaddr_dl, sdl_data) + name.len();
        let mut msg = vec![0; len];
        msg[..2].copy_from_slice(&(len as u16).to_ne_bytes());
        msg[2] = libc::RTM_VERSION as u8;
        msg[3] = libc::RTM_IFINFO2 as u8;
        msg[offset_of!(if_msghdr2, ifm_flags)] = libc::IFF_UP as u8;
        msg[offset_of!(if_msghdr2, ifm_addrs)] = 0x10;
        msg[offset + offset_of!(sockaddr_dl, sdl_nlen)] = name.len() as u8;
        msg[offset + offset_of!(sockaddr_dl, sdl_data)..].copy_from_slice(name.as_bytes());
        messages.extend(msg);
    }
    assert_eq!(parse_interfaces(&messages).unwrap().len(), 2);
    messages.pop();
    assert_eq!(parse_interfaces(&messages), None);
    assert_eq!(parse_interfaces(&[0; 4]), None);
}

#[test]
fn cpu_uses_all_cores_and_includes_nice_ticks() {
    let before = [[100, 200, 300, 400], [10, 20, 30, 40]];
    let after = [[110, 220, 330, 440], [20, 30, 90, 40]];
    assert_eq!(cpu_percent(&before, &after), Some(50.0));
    assert_eq!(cpu_percent(&before, &before), None);
    assert_eq!(cpu_percent(&[[0; 4]], &[[0, 0, 10, 0]]), Some(0.0));
    assert_eq!(cpu_percent(&[[0; 4]], &[[0, 0, 0, 10]]), Some(100.0));
}

#[test]
fn cpu_discards_wrap_or_core_count_change() {
    assert_eq!(cpu_percent(&[[u32::MAX, 0, 0, 0]], &[[0, 0, 1, 0]]), None);
    assert_eq!(cpu_percent(&[[0; 4]], &[[1; 4]; 2]), None);
    assert_eq!(
        cpu_percent(&[[i32::MAX as u32, 0, 0, 0]], &[[1 << 31, 0, 1, 0]]),
        Some(50.0)
    );
}

#[test]
fn memory_counts_internal_wired_and_compressed_less_purgeable() {
    assert_eq!(used_memory_bytes(120, 20, 40, 10, 16_384), 150 * 16_384);
    assert_eq!(used_memory_bytes(5, 10, 40, 1, 4096), 36 * 4096);
    assert_eq!(used_memory_bytes(1, 2, 0, 0, 4096), 0);
}

fn footprint() -> u64 {
    let mut usage = MaybeUninit::<libc::rusage_info_v4>::uninit();
    // SAFETY: the buffer matches RUSAGE_INFO_V4 and is initialized on success.
    unsafe {
        assert_eq!(
            libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V4,
                usage.as_mut_ptr().cast()
            ),
            0
        );
        usage.assume_init().ri_phys_footprint
    }
}

#[test]
fn repeated_mach_samples_do_not_grow_footprint() {
    const CHILD: &str = "ANYONE_SYSTEM_FOOTPRINT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // Keep unrelated parallel tests out of the footprint measurement.
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "observe::system::tests::repeated_mach_samples_do_not_grow_footprint",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let mut sampler = SystemSampler::default();
    for _ in 0..512 {
        let sample = sampler.sample();
        assert!(!sampler.previous_ticks.is_empty());
        assert!((1..=sample.mem_total_bytes).contains(&sample.mem_used_bytes));
    }
    // Kernel and allocator bookkeeping can fluctuate by a few pages.
    // An unreleased touched Mach buffer costs at least one page per sample.
    // SAFETY: sysconf has no memory or ownership preconditions.
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap();
    let before = footprint();
    let mut batches = [0; 8];
    for batch in &mut batches {
        for _ in 0..1024 {
            sampler.sample();
        }
        *batch = footprint();
    }
    assert!(
        batches.iter().all(|&bytes| bytes <= before + 8 * page_size),
        "phys_footprint: {before} -> {batches:?}"
    );
}
