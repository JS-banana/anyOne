use super::*;
use std::mem::MaybeUninit;

const FIXTURES: [&[u8]; 5] = [
    include_bytes!("../../../anyone-core/tests/fixtures/claude2.pty.bin"),
    include_bytes!("../../../anyone-core/tests/fixtures/claude4.pty.bin"),
    include_bytes!("../../../anyone-core/tests/fixtures/codex2.pty.bin"),
    include_bytes!("../../../anyone-core/tests/fixtures/agy2.pty.bin"),
    include_bytes!("../../../anyone-core/tests/fixtures/pi1.pty.bin"),
];

fn usage(pid: i32) -> libc::rusage_info_v4 {
    let mut info = MaybeUninit::<libc::rusage_info_v4>::uninit();
    // SAFETY: RUSAGE_INFO_V4 describes this writable buffer, initialized on
    // success; pid is the live daemon subprocess created by this benchmark.
    unsafe {
        assert_eq!(
            libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast()),
            0,
            "proc_pid_rusage: {}",
            std::io::Error::last_os_error()
        );
        info.assume_init()
    }
}

// The project keeps libc as its sole system dependency. Darwin reports
// Mach ticks here, unlike getrusage(2)'s timeval fields.
#[allow(deprecated)]
fn cpu(info: &libc::rusage_info_v4) -> f64 {
    let mut base = libc::mach_timebase_info_data_t { numer: 0, denom: 0 };
    // SAFETY: base is writable storage for Darwin's timebase output.
    let status = unsafe { libc::mach_timebase_info(&mut base) };
    assert_eq!(status, libc::KERN_SUCCESS);
    (info.ri_user_time + info.ri_system_time) as f64 * f64::from(base.numer)
        / f64::from(base.denom)
        / 1_000_000_000.0
}

#[test]
#[ignore = "release benchmark: throughput, idle CPU, and full-ring footprint"]
fn daemon_benchmarks() {
    throughput();
    idle();
    footprint();
}

fn throughput() {
    // M1-a bench_pty fixtures, repeated to the same ~100 MB size. The daemon
    // path adds IPC and client decoding but has no VT parser or renderer.
    let home = temp();
    let mixed = FIXTURES.concat();
    let repeat = 100_000_000usize.div_ceil(mixed.len());
    let bytes = mixed.len() * repeat;
    let mut file = fs::File::create(home.path().join("fixture")).unwrap();
    for _ in 0..repeat {
        file.write_all(&mixed).unwrap();
    }
    drop(file);
    let mut daemon = Binary::launch(home.path(), None);
    let mut client = Client::connect(home.path());
    client.hello(VERSION, "bench");
    let id = uuid(26);
    client.spawn(home.path(), id, "/bin/stty -echo; printf ready; IFS= read -r go; /bin/stty raw -echo; exec /bin/cat fixture");
    assert_eq!(client.output(id, 0, 5), b"ready");
    let before = cpu(&usage(daemon.pid()));
    let start = Instant::now();
    client.send(Request::Input {
        request_id: 3,
        uuid: id,
        bytes: b"go\n".to_vec(),
    });
    let mut next = 5;
    loop {
        match client.recv() {
            Message::Output {
                uuid,
                offset,
                bytes,
            } => {
                assert_eq!((uuid, offset), (id, next));
                next += bytes.len() as u64;
            }
            Message::InputFlushed { uuid, bytes: 3 } if uuid == id => (),
            Message::Exit {
                uuid,
                exit: Exit::Code(0),
            } if uuid == id => break,
            other => panic!("unexpected in throughput bench: {other:?}"),
        }
    }
    let wall = start.elapsed().as_secs_f64();
    let used = cpu(&usage(daemon.pid())) - before;
    assert_eq!(next, bytes as u64 + 5);
    println!(
        "throughput: {bytes} bytes, {wall:.3}s, {:.2} MB/s, daemon CPU={used:.3}s",
        bytes as f64 / 1_000_000.0 / wall
    );
    assert!(daemon.term().success());
}

fn idle() {
    let home = temp();
    let mut daemon = Binary::launch(home.path(), None);
    let mut client = Client::connect(home.path());
    client.hello(VERSION, "bench");
    for i in 0..10 {
        client.spawn(home.path(), uuid(100 + i), "exec /bin/sleep 30");
    }
    std::thread::sleep(Duration::from_millis(100));
    let before = cpu(&usage(daemon.pid()));
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(3));
    let used = cpu(&usage(daemon.pid())) - before;
    let wall = start.elapsed().as_secs_f64();
    assert!(
        client
            .list()
            .iter()
            .all(|session| session.group_alive && session.tail == 0)
    );
    println!(
        "idle: 10 sessions, {wall:.3}s, {used:.6}s daemon CPU ({:.4}%)",
        100.0 * used / wall
    );
    assert!(daemon.term().success());
}

fn footprint() {
    let home = temp();
    let mut daemon = Binary::launch(home.path(), None);
    let mut observer = Client::connect(home.path());
    observer.hello(VERSION, "bench");
    let blocks = CAPACITY / MAX_DATA + 1;
    let writer = format!(
        "/bin/stty raw -echo; exec /bin/dd if=/dev/zero bs={MAX_DATA} count={blocks} 2>/dev/null"
    );
    for i in 0..15 {
        let mut client = Client::connect(home.path());
        client.hello(VERSION, "bench");
        client.spawn(home.path(), uuid(200 + i), &writer);
    }
    eventually(|| {
        let list = observer.list();
        list.len() == 15
            && list.iter().all(|s| {
                s.head == MAX_DATA as u64
                    && s.tail - s.head == CAPACITY as u64
                    && s.exit == Some(Exit::Code(0))
            })
    });
    let mb = usage(daemon.pid()).ri_phys_footprint as f64 / 1_000_000.0;
    println!(
        "footprint: 15 full {} KiB rings, {mb:.2} MB daemon phys_footprint",
        CAPACITY / 1024
    );
    assert!(daemon.term().success());
}
