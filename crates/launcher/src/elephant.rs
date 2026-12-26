//! Client for the elephant search daemon (used by walker). Optional: it adds
//! commands, clipboard, web search, files and unit conversion to what the
//! launcher finds itself. Applications are not asked for here (`apps.rs`).
//!
//! Elephant communicates over a Unix socket with a binary framing protocol:
//! Request:  [1B type] [1B format] [4B big-endian length] [protobuf payload]
//! Response: [1B status] [4B big-endian length] [protobuf payload]

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use crate::protobuf::{Field, fields, put_number, put_str};

// ── Wire protocol constants ─────────────────────────────────────────────────

const MSG_TYPE_QUERY: u8 = 0;
const MSG_TYPE_ACTIVATE: u8 = 1;
const FORMAT_PROTOBUF: u8 = 0;

const RESP_QUERY_ITEM: u8 = 0;
const RESP_QUERY_ASYNC_ITEM: u8 = 1;
const RESP_QUERY_NO_RESULTS: u8 = 254;
const RESP_QUERY_DONE: u8 = 255;

/// Cap on a single response frame's declared length, to guard against an
/// allocation bomb from a desynced or misbehaving daemon.
const MAX_FRAME_LEN: u32 = 4 * 1024 * 1024;
/// Overall wall-clock budget for a query, since the per-read socket timeout
/// resets on every frame and won't catch a daemon that streams without DONE.
const QUERY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

// ── Public types ────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub identifier: String,
    pub text: String,
    pub subtext: String,
    pub icon: String,
    pub provider: String,
    pub score: i32,
    pub actions: Vec<String>,
}

// ── Messages ────────────────────────────────────────────────────────────────
// Elephant's own schema, internal/comm/pb/pb.proto, as far as it is used here.
// A field with its default value (empty, 0) is left out, as proto3 has it.

/// `QueryRequest`: providers 1, query 2, maxresults 3.
fn query_request(text: &str, providers: &[&str], max_results: i32) -> Vec<u8> {
    let mut out = Vec::new();
    for provider in providers {
        put_str(&mut out, 1, provider);
    }
    if !text.is_empty() {
        put_str(&mut out, 2, text);
    }
    if max_results != 0 {
        put_number(&mut out, 3, i64::from(max_results) as u64);
    }
    out
}

/// `ActivateRequest`: provider 1, identifier 2, action 3, query 4.
fn activate_request(provider: &str, identifier: &str, action: &str, query: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for (field, text) in (1..).zip([provider, identifier, action, query]) {
        if !text.is_empty() {
            put_str(&mut out, field, text);
        }
    }
    out
}

/// The `Item` (field 2) of a `QueryResponse`. `None` when there is none, or
/// the bytes are not one.
fn response_item(payload: &[u8]) -> Option<SearchResult> {
    let item = fields(payload)?
        .into_iter()
        .rev()
        .find_map(|(field, value)| match value {
            Field::Bytes(b) if field == 2 => Some(b),
            _ => None,
        })?;
    let mut result = SearchResult {
        identifier: String::new(),
        text: String::new(),
        subtext: String::new(),
        icon: String::new(),
        provider: String::new(),
        score: 0,
        actions: Vec::new(),
    };
    for (field, value) in fields(item)? {
        match field {
            1 => result.identifier = value.text(),
            2 => result.text = value.text(),
            3 => result.subtext = value.text(),
            4 => result.icon = value.text(),
            5 => result.provider = value.text(),
            6 => result.score = value.int32(),
            13 => result.actions.push(value.text()),
            _ => {}
        }
    }
    Some(result)
}

// ── Socket path ─────────────────────────────────────────────────────────────

fn socket_path() -> PathBuf {
    // The harnesses point this at nothing for a Helm with no elephant
    // (`POSTURE_ELEPHANT_SOCKET=/nonexistent`), and at a socket nobody
    // listens on for one that does not answer.
    if let Some(p) = std::env::var_os("POSTURE_ELEPHANT_SOCKET") {
        return PathBuf::from(p);
    }
    posture_base_core::paths::runtime_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("elephant/elephant.sock")
}

/// Whether elephant is there to be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Up,
    /// Its socket is there and it did not answer.
    Down,
    /// No socket: this computer does not run it, which is no fault.
    Absent,
}

impl Daemon {
    /// What a failed query says about it.
    pub fn from_error(e: &io::Error) -> Daemon {
        if e.kind() == io::ErrorKind::NotFound {
            Daemon::Absent
        } else {
            Daemon::Down
        }
    }
}

// ── Connection ──────────────────────────────────────────────────────────────

fn connect() -> io::Result<UnixStream> {
    let path = socket_path();
    let stream = UnixStream::connect(&path)?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(1)))?;
    Ok(stream)
}

/// One request frame: type, format, big-endian length, payload.
fn send_message(stream: &mut impl Write, msg_type: u8, payload: &[u8]) -> io::Result<()> {
    let mut buf = vec![msg_type, FORMAT_PROTOBUF];
    buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    buf.extend_from_slice(payload);
    stream.write_all(&buf)
}

/// One response frame's header: the status and the payload's length.
fn read_response_header(stream: &mut impl Read) -> io::Result<(u8, u32)> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header)?;
    let status = header[0];
    let length = u32::from_be_bytes([header[1], header[2], header[3], header[4]]);
    Ok((status, length))
}

// ── Public API ──────────────────────────────────────────────────────────────

/// Query elephant for search results. Returns up to `max_results` items.
/// This is a blocking call — run on a background thread.
pub fn query(
    search_text: &str,
    providers: &[&str],
    max_results: i32,
) -> io::Result<Vec<SearchResult>> {
    let mut stream = connect()?;

    let payload = query_request(search_text, providers, max_results);
    send_message(&mut stream, MSG_TYPE_QUERY, &payload)?;

    let mut results = Vec::new();
    let deadline = std::time::Instant::now() + QUERY_DEADLINE;

    loop {
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "elephant query exceeded overall deadline",
            ));
        }

        let (status, length) = match read_response_header(&mut stream) {
            Ok(h) => h,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => break,
            Err(e) => return Err(e),
        };

        match status {
            RESP_QUERY_DONE | RESP_QUERY_NO_RESULTS => break,
            RESP_QUERY_ITEM | RESP_QUERY_ASYNC_ITEM => {
                if length == 0 {
                    continue;
                }
                if length > MAX_FRAME_LEN {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("elephant response frame too large ({length} bytes)"),
                    ));
                }
                let mut payload = vec![0u8; length as usize];
                stream.read_exact(&mut payload)?;

                results.extend(response_item(&payload));
            }
            _ => {
                // Unknown status — skip the payload
                if length > 0 {
                    if length > MAX_FRAME_LEN {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("elephant response frame too large ({length} bytes)"),
                        ));
                    }
                    let mut skip = vec![0u8; length as usize];
                    let _ = stream.read_exact(&mut skip);
                }
            }
        }
    }

    // Sort by score descending
    results.sort_by_key(|r| std::cmp::Reverse(r.score));
    Ok(results)
}

/// Activate a search result item. This is a blocking call.
pub fn activate(
    provider: &str,
    identifier: &str,
    action: &str,
    query_text: &str,
) -> io::Result<()> {
    let mut stream = connect()?;

    let payload = activate_request(provider, identifier, action, query_text);
    send_message(&mut stream, MSG_TYPE_ACTIVATE, &payload)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn a_missing_socket_is_no_daemon_and_a_dead_one_is_down() {
        let path = std::env::temp_dir().join(format!("posture-el-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // A process another test starts holds a copy of the listener until it
        // runs its own program, and until then the socket still answers.
        let state = || {
            for _ in 0..500 {
                match UnixStream::connect(&path) {
                    Err(e) => return Daemon::from_error(&e),
                    Ok(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
            Daemon::Up
        };
        assert_eq!(state(), Daemon::Absent);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert_eq!(state(), Daemon::Down);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_request_is_type_format_length_payload() {
        let mut out = Cursor::new(Vec::new());
        send_message(&mut out, MSG_TYPE_ACTIVATE, b"abc").unwrap();
        assert_eq!(
            out.into_inner(),
            [
                MSG_TYPE_ACTIVATE,
                FORMAT_PROTOBUF,
                0,
                0,
                0,
                3,
                b'a',
                b'b',
                b'c'
            ]
        );
        let mut out = Cursor::new(Vec::new());
        send_message(&mut out, MSG_TYPE_QUERY, &[]).unwrap();
        assert_eq!(
            out.into_inner(),
            [MSG_TYPE_QUERY, FORMAT_PROTOBUF, 0, 0, 0, 0]
        );
    }

    #[test]
    fn a_response_header_is_status_and_big_endian_length() {
        let mut input = Cursor::new(vec![RESP_QUERY_ITEM, 0, 0, 1, 2, 0xff]);
        assert_eq!(
            read_response_header(&mut input).unwrap(),
            (RESP_QUERY_ITEM, 258)
        );
        // The payload is left for the caller.
        assert_eq!(input.position(), 5);
        // A header cut short is an error, not a guess.
        let mut short = Cursor::new(vec![RESP_QUERY_DONE, 0, 0]);
        assert_eq!(
            read_response_header(&mut short).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    /// The bytes `protoc --encode` makes of the same messages with elephant's
    /// own schema.
    #[test]
    fn requests_are_what_protoc_writes() {
        assert_eq!(
            query_request("fire", &["files", "calc"], 5),
            b"\x0a\x05files\x0a\x04calc\x12\x04fire\x18\x05"
        );
        assert_eq!(
            activate_request("files", "id", "", "q"),
            b"\x0a\x05files\x12\x02id\x22\x01q"
        );
    }

    /// As above: every field of an item set, the ones we do not read among them.
    #[test]
    fn a_response_from_protoc_is_read() {
        let item = b"\x0a\x02id\x12\x04Fire\x1a\x01s\x22\x01i\x2a\x05files\
            \x30\xfd\xff\xff\xff\xff\xff\xff\xff\xff\x01\x3a\x0c\x08\x01\x12\x04text\
            \x1a\x02\x00\x01\x40\x01\x4a\x01m\x52\x01p\x5a\x01t\x62\x01x\
            \x6a\x04open\x6a\x06reveal";
        let mut payload = b"\x0a\x04fire\x12".to_vec();
        payload.push(item.len() as u8);
        payload.extend_from_slice(item);
        payload.extend_from_slice(b"\x18\x07");
        let r = response_item(&payload).unwrap();
        assert_eq!(
            [&r.identifier, &r.text, &r.subtext, &r.icon, &r.provider],
            ["id", "Fire", "s", "i", "files"]
        );
        assert_eq!(r.score, -3);
        assert_eq!(r.actions, ["open", "reveal"]);
        // No item, and bytes that are not a message.
        assert!(response_item(b"\x0a\x04fire").is_none());
        assert!(response_item(&payload[..20]).is_none());
    }
}
