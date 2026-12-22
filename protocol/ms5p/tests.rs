use super::*;

const DATA: &[u8] = include_bytes!("data.bin");
const RECEIPT: &[u8] = include_bytes!("receipt.serial");

#[test]
fn local_data_fragments() {
    let mut bytes = [0u8; 1280];
    bytes[1275..].copy_from_slice(&DATA[HEADER..]);
    let id = Frame::decode(DATA, 5).unwrap().id;
    let mut frames = data_frames(&bytes, id, 8, 2, 86400, 5).unwrap();
    let first = frames.next().unwrap();
    assert_eq!(first.payload.as_ptr(), bytes.as_ptr());
    assert_eq!(first.count, 256);
    let mut out = [0; MAX_SERIAL];
    let n = frames.last().unwrap().encode(&mut out, 5, false).unwrap();
    assert_eq!(&out[..n], DATA);
    assert_eq!(fragment_count(262144, 1024), Ok(256));
    assert_eq!(fragment_count(262145, 1024), Err(Error::Fragment));
    assert_eq!(fragment_count(usize::MAX, 1), Err(Error::Fragment));
    assert_eq!(fragment_count(1, 0), Err(Error::Limit));
    assert_eq!(fragment_count(1, 1025), Err(Error::Limit));
    assert!(data_frames(&bytes, id, 0, 2, 60, 5).is_err());
    assert!(data_frames(&bytes, id, 1, 2, 0, 5).is_err());
    assert_eq!(data_frames(&[], id, 1, 0, 1, 1).unwrap().count(), 1);
    let last = data_frames(&bytes[..7], id, 1, 0, 1, 5).unwrap().last().unwrap();
    assert_eq!((last.index, last.count, last.payload.len()), (1, 2, 2));
}

#[test]
fn shared_vectors() {
    let frame = Frame::decode(DATA, 5).unwrap();
    assert_eq!(
        frame,
        Frame {
            kind: 4,
            id: 0x00112233445566778899aabbccddeeffu128.to_be_bytes(),
            hops: 8,
            priority: 2,
            index: 255,
            count: 256,
            lifetime: 86400,
            payload: &[0, 255, 128, 77, 53],
        }
    );
    assert_eq!(frame.payload.as_ptr(), DATA[HEADER..].as_ptr());
    let mut buf = [0; MAX_SERIAL];
    let n = frame.encode(&mut buf, 5, false).unwrap();
    assert_eq!(&buf[..n], DATA);
    let (receipt, tail) = Frame::serial(RECEIPT, 2).unwrap().unwrap();
    assert!(tail.is_empty());
    assert_eq!(
        receipt,
        Frame {
            kind: 6,
            id: 0xffeeddccbbaa99887766554433221100u128.to_be_bytes(),
            hops: 0,
            priority: 1,
            index: 0,
            count: 1,
            lifetime: 1,
            payload: &[0xde, 0xad],
        }
    );
    let n = receipt.encode(&mut buf, 2, true).unwrap();
    assert_eq!(&buf[..n], RECEIPT);
}

#[test]
fn serial_boundaries() {
    for size in 0..RECEIPT.len() {
        assert_eq!(Frame::serial(&RECEIPT[..size], 2), Ok(None));
    }
    let mut pair = [0; 88];
    pair[..44].copy_from_slice(RECEIPT);
    pair[44..].copy_from_slice(RECEIPT);
    let (first, rest) = Frame::serial(&pair, 2).unwrap().unwrap();
    assert_eq!(rest, RECEIPT);
    assert_eq!(Frame::serial(rest, 2), Ok(Some((first, &[][..]))));
    for n in [0u32, 37, 41, u32::MAX] {
        assert_eq!(Frame::serial(&n.to_be_bytes(), 2), Err(Error::Length));
    }
    pair[3] = 39;
    assert_eq!(Frame::serial(&pair[..42], 2), Err(Error::Length));
    pair[3] = 40;
    pair[10] = 1;
    assert_eq!(Frame::serial(&pair[..42], 2), Err(Error::Flags));
}

#[test]
fn malformed_datagrams() {
    for size in 0..DATA.len() {
        assert!(Frame::decode(&DATA[..size], MAX_PAYLOAD).is_err());
    }
    for (offset, byte, error) in [
        (0, 0, Error::Magic),
        (4, 2, Error::Version),
        (5, 0, Error::Kind),
        (5, 9, Error::Kind),
        (7, 1, Error::Flags),
        (8, 255, Error::Length),
        (11, 4, Error::Length),
        (28, 9, Error::Hops),
        (30, 1, Error::Fragment),
        (32, 0, Error::Fragment),
        (33, 1, Error::Fragment),
        (37, 129, Error::Lifetime),
    ] {
        let mut bad = [0; 43];
        bad.copy_from_slice(DATA);
        bad[offset] = byte;
        assert_eq!(Frame::decode(&bad, MAX_PAYLOAD), Err(error));
    }
    for limit in [0, 4, 1025, usize::MAX] {
        assert_eq!(Frame::decode(DATA, limit), Err(Error::Limit));
    }
}

#[test]
fn bounded_encoding() {
    let mut frame = Frame::decode(DATA, 5).unwrap();
    let mut buf = [0xcc; MAX_SERIAL];
    assert_eq!(frame.encode(&mut buf[..42], 5, false), Err(Error::Buffer));
    frame.lifetime = 0;
    assert_eq!(frame.encode(&mut buf, 5, true), Err(Error::Expired));
    frame.lifetime = 1;
    frame.payload = &[0; MAX_PAYLOAD + 1];
    assert_eq!(frame.encode(&mut buf, MAX_PAYLOAD, true), Err(Error::Limit));
    assert_eq!(buf, [0xcc; MAX_SERIAL]);
    frame.payload = &[0xff; MAX_PAYLOAD];
    for kind in 1..=8 {
        frame.kind = kind;
        assert_eq!(frame.encode(&mut buf, MAX_PAYLOAD, true), Ok(MAX_SERIAL));
        assert_eq!(Frame::serial(&buf, MAX_PAYLOAD), Ok(Some((frame, &[][..]))));
    }
}

#[test]
fn relay_limits() {
    let frame = Frame::decode(DATA, 5).unwrap();
    let mut next = frame;
    for hop in 1..=8 {
        next = next.forwarded(Duration::from_millis(1001), 5).unwrap();
        assert_eq!(
            next,
            Frame {
                hops: 8 - hop,
                lifetime: 86400 - 2 * u32::from(hop),
                ..frame
            }
        );
    }
    assert_eq!(next.forwarded(Duration::ZERO, 5), Err(Error::Hops));
    assert_eq!(frame.forwarded(Duration::ZERO, 4), Err(Error::Limit));
    for time in [Duration::from_secs(86400), Duration::MAX] {
        assert_eq!(frame.forwarded(time, 5), Err(Error::Expired));
    }
}

#[test]
fn reorder_and_deduplicate() {
    let now = Duration::ZERO;
    let last = Frame {
        count: 2,
        index: 1,
        ..Frame::decode(DATA, 5).unwrap()
    };
    let first = Frame {
        index: 0,
        payload: &[42],
        lifetime: 2,
        ..last
    };
    let mut message = Assembly::new(1, last, now).unwrap();
    let mut out = [0xaa; 6];
    assert_eq!(message.assemble(now, &mut out), Err(Error::Incomplete));
    assert_eq!(message.insert(&2, first, now), Err(Error::Mismatch));
    for bad in [
        Frame {
            id: [9; 16],
            ..first
        },
        Frame { count: 3, ..first },
        Frame { kind: 5, ..first },
    ] {
        assert_eq!(message.insert(&1, bad, now), Err(Error::Mismatch));
    }
    assert_eq!(message.insert(&1, last, now), Ok(false));
    assert_eq!(
        message.insert(
            &1,
            Frame {
                payload: &[7],
                ..last
            },
            now
        ),
        Err(Error::Conflict)
    );
    assert_eq!(message.missing(), 1);
    assert_eq!(message.insert(&1, first, now), Ok(true));
    assert_eq!(message.missing(), 0);
    assert_eq!(message.assemble(now, &mut out[..5]), Err(Error::Buffer));
    assert_eq!(out, [0xaa; 6]);
    assert_eq!(message.assemble(now, &mut out), Ok(6));
    assert_eq!(out, [42, 0, 255, 128, 77, 53]);
    assert_eq!(
        message.assemble(Duration::from_secs(2), &mut out),
        Err(Error::Expired)
    );
    let mut stale = Assembly::new(1, first, now).unwrap();
    assert_eq!(
        stale.insert(&1, last, Duration::from_secs(2)),
        Err(Error::Expired)
    );
    assert_eq!(stale.missing(), 1);
}

#[test]
fn maximum_object() {
    let now = Duration::ZERO;
    let frame = Frame {
        payload: &[1; MAX_PAYLOAD],
        ..Frame::decode(DATA, 5).unwrap()
    };
    let mut message = Assembly::new(1, frame, now).unwrap();
    for index in (0..255).rev() {
        assert_eq!(message.insert(&1, Frame { index, ..frame }, now), Ok(true));
    }
    let mut out = [0; 256 * 1024];
    assert_eq!(message.assemble(now, &mut out), Ok(256 * 1024));
    assert!(out.iter().all(|&b| b == 1));
}
