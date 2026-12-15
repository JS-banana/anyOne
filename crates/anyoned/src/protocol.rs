//! Wire v1: little-endian integers; length excludes its own four bytes.
//! Fields are encoded in declaration order. Lists have a u32 element count;
//! booleans are 0/1 bytes; exit tags are 0 (unknown), 1 (code), 2 (signal).
use std::{fmt, io};

pub const VERSION: u32 = 1;
/// Echoed only when both peers offer conditional retirement. The v1 Hello
/// framing and executable identity stay unchanged for older clients.
pub const RELEASE_SUFFIX: &str = ";reserve-exited";
pub const MAX_FRAME: usize = 1024 * 1024;
pub const MAX_DATA: usize = 64 * 1024;
pub const MAX_RESTORE: usize = 32 * 1024;
const OUTPUT: u8 = 0x86;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Uuid([u8; 36]);

impl Uuid {
    /// Accept either case, and canonicalize so case cannot bypass uniqueness.
    pub fn new(mut bytes: [u8; 36]) -> Option<Self> {
        for (i, byte) in bytes.iter_mut().enumerate() {
            if if matches!(i, 8 | 13 | 18 | 23) {
                *byte != b'-'
            } else {
                !byte.is_ascii_hexdigit()
            } {
                return None;
            }
            byte.make_ascii_lowercase();
        }
        Some(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 36] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl Size {
    /// A nonempty grid and cell size whose pixel dimensions fit Darwin winsize.
    pub fn valid(self) -> bool {
        self.cols.checked_mul(self.cell_w).is_some_and(|w| w > 0)
            && self.rows.checked_mul(self.cell_h).is_some_and(|h| h > 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub uuid: Uuid,
    pub pid: i32,
    pub size: Size,
    pub head: u64,
    pub tail: u64,
    pub exit: Option<Exit>,
    pub group_alive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ErrorCode {
    InvalidArgument = 1,
    AlreadyExists = 2,
    UnknownSession = 3,
    NotRunning = 4,
    QueueFull = 5,
    Busy = 6,
    ProtocolMismatch = 7,
    TooLarge = 8,
    System = 9,
}

// A single layout declaration drives each direction of the codec. Request
// 0x01 and 0x0a and response 0x81 are frozen across protocol versions.
macro_rules! frames {
    ($name:ident, $allow_tail:expr; $($tag:pat => $kind:ident { $($field:ident: $ty:ty),+ } = $number:expr),+ $(,)?) => {
        #[derive(PartialEq, Eq)]
        pub enum $name { $($kind { $($field: $ty),+ }),+ }

        impl $name {
            pub fn encode(&self) -> io::Result<Vec<u8>> {
                self.validate()?;
                let mut w = Writer(vec![0; 4]);
                match self {
                    $(Self::$kind { $($field),+ } => {
                        w.put(&[$number])?;
                        $($field.write(&mut w)?;)+
                    }),+
                }
                Ok(w.finish())
            }

            /// Decode exactly one complete frame, including its length prefix.
            pub fn decode(frame: &[u8]) -> io::Result<Self> {
                let (prefix, body) = frame.split_first_chunk::<4>().ok_or_else(invalid)?;
                if body.len() != frame_len(*prefix)? {
                    return Err(invalid());
                }
                let mut r = Reader(body);
                let tag = r.byte()?;
                let result = match tag {
                    $($tag => Self::$kind { $($field: Wire::read(&mut r)?),+ }),+,
                    _ => return Err(invalid()),
                };
                if !($allow_tail)(tag) && !r.0.is_empty() {
                    return Err(invalid());
                }
                result.validate()?;
                Ok(result)
            }
        }
    };
}

frames! { Request, |tag| tag == 0x01;
    0x01 => Hello { request_id: u32, protocol: u32, client_version: String } = 0x01,
    0x02 => Spawn { request_id: u32, uuid: Uuid, argv: Vec<String>, cwd: String,
                    env: Vec<(String, String)>, size: Size } = 0x02,
    0x03 => Attach { request_id: u32, uuid: Uuid, from: u64 } = 0x03,
    0x04 => Detach { request_id: u32, uuid: Uuid } = 0x04,
    0x05 => Input { request_id: u32, uuid: Uuid, bytes: Vec<u8> } = 0x05,
    0x06 => Resize { request_id: u32, uuid: Uuid, size: Size } = 0x06,
    0x07 => Restore { request_id: u32, uuid: Uuid, at: u64, bytes: Vec<u8> } = 0x07,
    0x08 => Close { request_id: u32, uuid: Uuid } = 0x08,
    0x09 => List { request_id: u32 } = 0x09,
    0x0a => Shutdown { request_id: u32 } = 0x0a,
    0x0b => ReserveExited { request_id: u32, uuids: Vec<Uuid> } = 0x0b,
    0x0c => ResolveExited { request_id: u32, reservation: u32, commit: bool } = 0x0c,
}

frames! { Message, |tag| tag == 0x81;
    0x81 => Hello { request_id: u32, protocol: u32, daemon_version: String,
                    pid: i32, alive_sessions: u32 } = 0x81,
    0x82 => Ok { request_id: u32 } = 0x82,
    0x83 => Error { request_id: u32, code: ErrorCode, message: String } = 0x83,
    0x84 => Spawned { request_id: u32, uuid: Uuid, pid: i32 } = 0x84,
    0x85 => Attached { request_id: u32, uuid: Uuid, pid: i32, size: Size, start: u64,
                       end: u64, truncated: bool, restore: Vec<u8>, exit: Option<Exit> } = 0x85,
    OUTPUT => Output { uuid: Uuid, offset: u64, bytes: Vec<u8> } = OUTPUT,
    0x87 => InputFlushed { uuid: Uuid, bytes: u32 } = 0x87,
    0x88 => Lagged { uuid: Uuid, at: u64 } = 0x88,
    0x89 => Detached { uuid: Uuid } = 0x89,
    0x8a => Exit { uuid: Uuid, exit: Exit } = 0x8a,
    0x8b => Sessions { request_id: u32, sessions: Vec<Session> } = 0x8b,
}

impl Request {
    pub fn request_id(&self) -> u32 {
        match *self {
            Self::Hello { request_id, .. }
            | Self::Spawn { request_id, .. }
            | Self::Attach { request_id, .. }
            | Self::Detach { request_id, .. }
            | Self::Input { request_id, .. }
            | Self::Resize { request_id, .. }
            | Self::Restore { request_id, .. }
            | Self::Close { request_id, .. }
            | Self::ReserveExited { request_id, .. }
            | Self::ResolveExited { request_id, .. }
            | Self::List { request_id }
            | Self::Shutdown { request_id } => request_id,
        }
    }

    fn validate(&self) -> io::Result<()> {
        // Oversized restore is a request error, not a malformed frame.
        match self {
            Self::Input { bytes, .. } if bytes.len() > MAX_DATA => Err(invalid()),
            _ => Ok(()),
        }
    }
}

impl Message {
    fn validate(&self) -> io::Result<()> {
        match self {
            Self::Output { bytes, .. } if bytes.len() > MAX_DATA => Err(invalid()),
            Self::Attached { restore, .. } if restore.len() > MAX_RESTORE => Err(invalid()),
            _ => Ok(()),
        }
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Self::Hello { .. } => "Hello",
            Self::Spawn { .. } => "Spawn",
            Self::Attach { .. } => "Attach",
            Self::Detach { .. } => "Detach",
            Self::Input { .. } => "Input",
            Self::Resize { .. } => "Resize",
            Self::Restore { .. } => "Restore",
            Self::Close { .. } => "Close",
            Self::ReserveExited { .. } => "ReserveExited",
            Self::ResolveExited { .. } => "ResolveExited",
            Self::List { .. } => "List",
            Self::Shutdown { .. } => "Shutdown",
        };
        let mut d = f.debug_struct(kind);
        d.field("request_id", &self.request_id());
        match self {
            Self::Hello { protocol, .. } => d.field("protocol", protocol),
            Self::Spawn {
                uuid, argv, env, ..
            } => d.field("uuid", uuid).field("argc", &argv.len()).field(
                "env_names",
                &env.iter()
                    .map(|(name, _)| name)
                    .filter(|name| !name.is_empty() && !name.contains(['=', '\0']))
                    .collect::<Vec<_>>(),
            ),
            Self::Input { uuid, bytes, .. } | Self::Restore { uuid, bytes, .. } => {
                d.field("uuid", uuid).field("bytes_len", &bytes.len())
            }
            _ => &mut d,
        };
        d.finish_non_exhaustive()
    }
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hello {
                request_id,
                protocol,
                pid,
                alive_sessions,
                ..
            } => f
                .debug_tuple("Hello")
                .field(&(*request_id, *protocol, *pid, *alive_sessions))
                .finish(),
            Self::Ok { request_id } => f.debug_tuple("Ok").field(request_id).finish(),
            Self::Error {
                request_id,
                code,
                message,
            } => f
                .debug_struct("Error")
                .field("request_id", request_id)
                .field("code", code)
                .field("message_len", &message.len())
                .finish(),
            Self::Spawned {
                request_id,
                uuid,
                pid,
            } => f
                .debug_tuple("Spawned")
                .field(&(*request_id, *uuid, *pid))
                .finish(),
            Self::Attached {
                request_id,
                uuid,
                start,
                end,
                truncated,
                restore,
                ..
            } => f
                .debug_struct("Attached")
                .field("request_id", request_id)
                .field("uuid", uuid)
                .field("range", &(*start..*end))
                .field("truncated", truncated)
                .field("restore_len", &restore.len())
                .finish_non_exhaustive(),
            Self::Output {
                uuid,
                offset,
                bytes,
            } => f
                .debug_struct("Output")
                .field("uuid", uuid)
                .field("offset", offset)
                .field("bytes_len", &bytes.len())
                .finish(),
            Self::InputFlushed { uuid, bytes } => f
                .debug_tuple("InputFlushed")
                .field(&(*uuid, *bytes))
                .finish(),
            Self::Lagged { uuid, at } => f.debug_tuple("Lagged").field(&(*uuid, *at)).finish(),
            Self::Detached { uuid } => f.debug_tuple("Detached").field(uuid).finish(),
            Self::Exit { uuid, exit } => f.debug_tuple("Exit").field(&(*uuid, *exit)).finish(),
            Self::Sessions {
                request_id,
                sessions,
            } => f
                .debug_tuple("Sessions")
                .field(&(*request_id, sessions))
                .finish(),
        }
    }
}

pub(crate) const OUTPUT_HEADER: usize = 4 + 1 + 36 + 8 + 4;

/// Serialize directly from the ring's slices into the sole in-flight buffer.
pub(crate) fn output_into(
    buf: &mut Vec<u8>,
    uuid: Uuid,
    offset: u64,
    a: &[u8],
    b: &[u8],
) -> io::Result<()> {
    let len = a.len().saturating_add(b.len());
    if len > MAX_DATA {
        return Err(invalid());
    }
    buf.clear();
    buf.reserve(OUTPUT_HEADER + len);
    buf.extend_from_slice(&((OUTPUT_HEADER - 4 + len) as u32).to_le_bytes());
    buf.push(OUTPUT);
    buf.extend_from_slice(uuid.as_bytes());
    buf.extend_from_slice(&offset.to_le_bytes());
    buf.extend_from_slice(&(len as u32).to_le_bytes());
    buf.extend_from_slice(a);
    buf.extend_from_slice(b);
    Ok(())
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid anyoned frame")
}

/// Length of the type and payload, validated before reading or allocating it.
pub fn frame_len(prefix: [u8; 4]) -> io::Result<usize> {
    let len = u32::from_le_bytes(prefix) as usize;
    (1..=MAX_FRAME)
        .contains(&len)
        .then_some(len)
        .ok_or_else(invalid)
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> io::Result<&'a [u8]> {
        let (value, rest) = self.0.split_at_checked(len).ok_or_else(invalid)?;
        self.0 = rest;
        Ok(value)
    }
    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| invalid())
    }
    fn byte(&mut self) -> io::Result<u8> {
        let [byte] = self.array()?;
        Ok(byte)
    }
    fn bytes(&mut self) -> io::Result<&'a [u8]> {
        let len = u32::read(self)?;
        self.take(len as usize)
    }
}

struct Writer(Vec<u8>);
impl Writer {
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > 4 + MAX_FRAME - self.0.len() {
            return Err(invalid());
        }
        self.0.extend_from_slice(bytes);
        Ok(())
    }
    fn count(&mut self, len: usize) -> io::Result<()> {
        u32::try_from(len).map_err(|_| invalid())?.write(self)
    }
    fn bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.count(bytes.len())?;
        self.put(bytes)
    }
    fn finish(mut self) -> Vec<u8> {
        let len = (self.0.len() - 4) as u32;
        // The sole Writer constructor reserves this four-byte prefix;
        // serialization only ever appends to it.
        self.0[..4].copy_from_slice(&len.to_le_bytes());
        self.0
    }
}

trait Wire: Sized {
    const MIN: usize;
    fn read(r: &mut Reader<'_>) -> io::Result<Self>;
    fn write(&self, w: &mut Writer) -> io::Result<()>;
}

macro_rules! ints {
    ($($ty:ty),+) => {$(impl Wire for $ty {
        const MIN: usize = size_of::<Self>();
        fn read(r: &mut Reader<'_>) -> io::Result<Self> {
            Ok(Self::from_le_bytes(r.array()?))
        }
        fn write(&self, w: &mut Writer) -> io::Result<()> { w.put(&self.to_le_bytes()) }
    })+};
}
ints!(u16, u32, u64, i32);

macro_rules! record {
    ($ty:ident, $($field:ident: $kind:ty),+) => {impl Wire for $ty {
        const MIN: usize = 0 $(+ <$kind as Wire>::MIN)+;
        fn read(r: &mut Reader<'_>) -> io::Result<Self> {
            Ok(Self { $($field: <$kind>::read(r)?),+ })
        }
        fn write(&self, w: &mut Writer) -> io::Result<()> {
            $(self.$field.write(w)?;)+
            Ok(())
        }
    }};
}
record!(Size, cols: u16, rows: u16, cell_w: u16, cell_h: u16);
record!(Session, uuid: Uuid, pid: i32, size: Size, head: u64, tail: u64, exit: Option<Exit>, group_alive: bool);

impl Wire for bool {
    const MIN: usize = 1;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        match r.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid()),
        }
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        w.put(&[u8::from(*self)])
    }
}

impl Wire for Uuid {
    const MIN: usize = 36;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        Self::new(r.array()?).ok_or_else(invalid)
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        w.put(&self.0)
    }
}

impl Wire for String {
    const MIN: usize = 4;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        std::str::from_utf8(r.bytes()?)
            .map(str::to_owned)
            .map_err(|_| invalid())
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        w.bytes(self.as_bytes())
    }
}

impl Wire for Vec<u8> {
    const MIN: usize = 4;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        Ok(r.bytes()?.to_vec())
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        w.bytes(self)
    }
}

impl<T: Wire> Wire for Vec<T> {
    const MIN: usize = 4;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        let count = u32::read(r)? as usize;
        if count > r.0.len() / T::MIN {
            return Err(invalid());
        }
        (0..count).map(|_| T::read(r)).collect()
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        w.count(self.len())?;
        for value in self {
            value.write(w)?;
        }
        Ok(())
    }
}

impl Wire for (String, String) {
    const MIN: usize = 2 * String::MIN;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        Ok((String::read(r)?, String::read(r)?))
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        self.0.write(w)?;
        self.1.write(w)
    }
}

impl Wire for Exit {
    const MIN: usize = 1;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        match r.byte()? {
            0 => Ok(Self::Unknown),
            1 => Ok(Self::Code(i32::read(r)?)),
            2 => Ok(Self::Signal(i32::read(r)?)),
            _ => Err(invalid()),
        }
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        match *self {
            Self::Unknown => w.put(&[0]),
            Self::Code(code) => {
                w.put(&[1])?;
                code.write(w)
            }
            Self::Signal(signal) => {
                w.put(&[2])?;
                signal.write(w)
            }
        }
    }
}

impl Wire for Option<Exit> {
    const MIN: usize = 1;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        bool::read(r)?.then(|| Exit::read(r)).transpose()
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        self.is_some().write(w)?;
        if let Some(exit) = self {
            exit.write(w)?;
        }
        Ok(())
    }
}

impl Wire for ErrorCode {
    const MIN: usize = 1;
    fn read(r: &mut Reader<'_>) -> io::Result<Self> {
        Ok(match r.byte()? {
            1 => Self::InvalidArgument,
            2 => Self::AlreadyExists,
            3 => Self::UnknownSession,
            4 => Self::NotRunning,
            5 => Self::QueueFull,
            6 => Self::Busy,
            7 => Self::ProtocolMismatch,
            8 => Self::TooLarge,
            9 => Self::System,
            _ => return Err(invalid()),
        })
    }
    fn write(&self, w: &mut Writer) -> io::Result<()> {
        w.put(&[*self as u8])
    }
}
