use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

pub struct Listener(UnixListener);

impl Listener {
    pub fn new(home: &Path) -> Self {
        let listener = UnixListener::bind(home.join("fixture.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }

    pub fn accept(&self) -> Worker {
        let timeout = Instant::now() + Duration::from_secs(10);
        let stream = loop {
            match self.0.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < timeout, "fixture did not connect");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("fixture accept: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        Worker(BufReader::new(stream))
    }
}

pub struct Worker(BufReader<UnixStream>);

impl Write for Worker {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.get_mut().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.get_mut().flush()
    }
}

impl Worker {
    pub fn event(&mut self) -> String {
        let mut line = String::new();
        self.0.read_line(&mut line).unwrap();
        line.trim_end().to_owned()
    }

    pub fn ready(&mut self) -> i32 {
        let line = self.event();
        let pid = line.strip_prefix("READY ").unwrap().parse().unwrap();
        assert!(pid > 1);
        pid
    }
}

pub fn script(worker: &str, root: &str) -> String {
    format!(
        r#"
        /usr/bin/perl -MPOSIX -MIO::Socket::UNIX -e '
            sub connect_fixture {{
                my $bus = IO::Socket::UNIX->new(Peer => "fixture.sock") or die "connect: $!";
                $bus->autoflush(1);
                return $bus;
            }}
            sub idle {{
                my ($bus) = @_;
                my $byte;
                # EOF also terminates the fixture on test panic or timeout.
                while (1) {{
                    my $count = sysread($bus, $byte, 1);
                    next if !defined($count) && $!{{EINTR}};
                    last if !defined($count) || !$count;
                }}
            }}
            my $bus = connect_fixture();
            {worker}
        ' </dev/null >/dev/null 2>&1 &
        {root}
    "#
    )
}
