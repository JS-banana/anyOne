use anyoned::protocol::*;

const ID: u32 = 0x04030201;
const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_w: 8,
    cell_h: 16,
};

fn uuid() -> Uuid {
    Uuid::new(*b"F00DBABE-0000-4000-8000-000000000001").unwrap()
}

#[test]
fn all_v1_frames_roundtrip_with_fixed_tags() {
    let uuid = uuid();
    assert_eq!(uuid.as_bytes(), b"f00dbabe-0000-4000-8000-000000000001");
    assert!(Uuid::new(*b"!00dbabe-0000-4000-8000-000000000001").is_none());
    let request_id = ID;
    let requests = [
        Request::Hello {
            request_id,
            protocol: VERSION,
            client_version: "old version".into(),
        },
        Request::Spawn {
            request_id,
            uuid,
            argv: vec!["/bin/sh".into(), "你好".into()],
            cwd: "/tmp".into(),
            env: vec![
                ("SECRET_KEY".into(), "never-log-me".into()),
                ("MALFORMED=also-secret".into(), String::new()),
            ],
            size: SIZE,
        },
        Request::Attach {
            request_id,
            uuid,
            from: 0x1234_0000_0000_5678,
        },
        Request::Detach { request_id, uuid },
        Request::Input {
            request_id,
            uuid,
            bytes: vec![0x97; MAX_DATA],
        },
        Request::Resize {
            request_id,
            uuid,
            size: SIZE,
        },
        Request::Restore {
            request_id,
            uuid,
            at: 44,
            bytes: vec![0xf0; MAX_RESTORE],
        },
        Request::Close { request_id, uuid },
        Request::List { request_id },
        Request::Shutdown { request_id },
    ];
    for (i, frame) in requests.iter().enumerate() {
        let wire = frame.encode().unwrap();
        assert_eq!(wire[4] as usize, i + 1);
        assert_eq!(&wire[5..9], &ID.to_le_bytes());
        assert_eq!(Request::decode(&wire).unwrap(), *frame);
    }
    let messages = [
        Message::Hello {
            request_id,
            protocol: VERSION,
            daemon_version: "test".into(),
            pid: 19,
            alive_sessions: 3,
        },
        Message::Ok { request_id },
        Message::Error {
            request_id,
            code: ErrorCode::NotRunning,
            message: "not running".into(),
        },
        Message::Spawned {
            request_id,
            uuid,
            pid: 100,
        },
        Message::Attached {
            request_id,
            uuid,
            pid: 100,
            size: SIZE,
            start: 22,
            end: 44,
            truncated: true,
            restore: vec![0xee; MAX_RESTORE],
            exit: Some(Exit::Signal(9)),
        },
        Message::Output {
            uuid,
            offset: 55,
            bytes: vec![0x81; MAX_DATA],
        },
        Message::InputFlushed { uuid, bytes: 55 },
        Message::Lagged { uuid, at: 22 },
        Message::Detached { uuid },
        Message::Exit {
            uuid,
            exit: Exit::Unknown,
        },
        Message::Sessions {
            request_id,
            sessions: vec![
                Session {
                    uuid,
                    pid: 99,
                    size: SIZE,
                    head: 100,
                    tail: 555,
                    exit: Some(Exit::Code(-1)),
                    group_alive: true,
                },
                Session {
                    uuid,
                    pid: 100,
                    size: SIZE,
                    head: 0,
                    tail: 1,
                    exit: None,
                    group_alive: false,
                },
            ],
        },
    ];
    for (i, frame) in messages.iter().enumerate() {
        let wire = frame.encode().unwrap();
        assert_eq!(wire[4] as usize, i + 0x81);
        assert_eq!(Message::decode(&wire).unwrap(), *frame);
    }
    for (i, code) in [
        ErrorCode::InvalidArgument,
        ErrorCode::AlreadyExists,
        ErrorCode::UnknownSession,
        ErrorCode::NotRunning,
        ErrorCode::QueueFull,
        ErrorCode::Busy,
        ErrorCode::ProtocolMismatch,
        ErrorCode::TooLarge,
        ErrorCode::System,
    ]
    .into_iter()
    .enumerate()
    {
        let error = Message::Error {
            request_id,
            code,
            message: String::new(),
        };
        let wire = error.encode().unwrap();
        assert_eq!(wire[9] as usize, i + 1);
        assert_eq!(Message::decode(&wire).unwrap(), error);
    }
    let spawn_dbg = format!("{:?}", requests[1]);
    assert!(spawn_dbg.contains("SECRET_KEY"));
    assert!(!spawn_dbg.contains("never-log-me"));
    assert!(!spawn_dbg.contains("also-secret"));
    assert!(!spawn_dbg.contains("/bin/sh"));
    for (debug, hidden, label) in [
        (format!("{:?}", requests[4]), "151, 151", "bytes_len"),
        (format!("{:?}", requests[6]), "240, 240", "bytes_len"),
        (format!("{:?}", messages[4]), "238, 238", "restore_len"),
        (format!("{:?}", messages[5]), "129, 129", "bytes_len"),
        (format!("{:?}", messages[2]), "not running", "message_len"),
    ] {
        assert!(debug.contains(label) && !debug.contains(hidden));
    }
}

#[test]
fn frozen_layouts_and_malformed_inputs() {
    let hello = Request::Hello {
        request_id: ID,
        protocol: 2,
        client_version: "x".into(),
    };
    assert_eq!(
        hello.encode().unwrap(),
        b"\x0e\0\0\0\x01\x01\x02\x03\x04\x02\0\0\0\x01\0\0\0x"
    );
    let mut extended = hello.encode().unwrap();
    extended[0] += 2;
    extended.extend_from_slice(&[0xff, 0x00]);
    assert_eq!(Request::decode(&extended).unwrap(), hello);
    let response = Message::Hello {
        request_id: ID,
        protocol: 1,
        daemon_version: "d".into(),
        pid: 31,
        alive_sessions: 2,
    };
    assert_eq!(
        response.encode().unwrap(),
        b"\x16\0\0\0\x81\x01\x02\x03\x04\x01\0\0\0\x01\0\0\0d\x1f\0\0\0\x02\0\0\0"
    );
    let mut extended_response = response.encode().unwrap();
    extended_response[0] += 2;
    extended_response.extend_from_slice(&[0xff, 0x00]);
    assert_eq!(Message::decode(&extended_response).unwrap(), response);
    let shutdown = Request::Shutdown { request_id: ID }.encode().unwrap();
    assert_eq!(&shutdown, b"\x05\0\0\0\x0a\x01\x02\x03\x04");
    for invalid in [
        b"\0\0\0\0".to_vec(),
        ((MAX_FRAME + 1) as u32).to_le_bytes().to_vec(),
        b"\x05\0\0\0\xff\x01\x02\x03\x04".to_vec(),
        b"\x03\0\0\0\x09\x01\x02".to_vec(), // complete frame, truncated payload
        shutdown[..shutdown.len() - 1].to_vec(), // truncated transport frame
    ] {
        assert_eq!(
            Request::decode(&invalid).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }
    let too_much = vec![0; MAX_DATA + 1];
    assert!(
        Request::Input {
            request_id: ID,
            uuid: uuid(),
            bytes: too_much.clone()
        }
        .encode()
        .is_err()
    );
    assert!(
        Message::Output {
            uuid: uuid(),
            offset: 0,
            bytes: too_much
        }
        .encode()
        .is_err()
    );
    assert!(
        Request::Hello {
            request_id: ID,
            protocol: VERSION,
            client_version: "x".repeat(MAX_FRAME)
        }
        .encode()
        .is_err()
    );
}
