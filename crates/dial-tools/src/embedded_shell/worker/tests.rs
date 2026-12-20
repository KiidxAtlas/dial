use super::*;
use std::io::Cursor;

#[test]
fn frame_roundtrip_and_eof() {
    let mut buf = Vec::new();
    let req = Request {
        id: 7,
        cwd: "/tmp".into(),
        script: "echo hi".into(),
        exported: vec![("FOO".into(), "bar".into())],
        return_exports: true,
    };
    let payload = serde_json::to_vec(&req).unwrap();
    write_frame(&mut buf, TAG_REQ, &payload).unwrap();
    write_frame(&mut buf, TAG_OUTPUT, b"hi\n").unwrap();
    write_frame(&mut buf, TAG_OUTPUT, b"").unwrap();

    let mut cursor = Cursor::new(buf);
    let (tag, body) = read_frame(&mut cursor).unwrap().unwrap();
    assert_eq!(tag, TAG_REQ);
    assert_eq!(serde_json::from_slice::<Request>(&body).unwrap(), req);

    let (tag, body) = read_frame(&mut cursor).unwrap().unwrap();
    assert_eq!(tag, TAG_OUTPUT);
    assert_eq!(body, b"hi\n");

    let (tag, body) = read_frame(&mut cursor).unwrap().unwrap();
    assert_eq!(tag, TAG_OUTPUT);
    assert!(body.is_empty());

    assert_eq!(read_frame(&mut cursor).unwrap(), None);
}

#[test]
fn frame_rejects_oversized_header() {
    let mut bytes = [0u8; 5];
    bytes[0] = TAG_OUTPUT;
    bytes[1..].copy_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_be_bytes());
    let mut cursor = Cursor::new(bytes);
    let err = read_frame(&mut cursor).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}
