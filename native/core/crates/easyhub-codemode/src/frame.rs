//! Framed stdio wire codec compatible with `easyhub-exthost`'s binary header layout:
//!
//! ```text
//! frame := len:u32be | kind:u8 | id:u32be | body
//! ```
//!
//! `len` counts everything after itself (`5 + body.len()`). `id` is the execution call id or
//! nested host tool call id, or `0` for session-level control frames (`READY`, `BYE`).

use std::io::Read;
use std::io::Write;

use bytes::Buf;
use bytes::Bytes;
use bytes::BytesMut;
use serde::Serialize;

use crate::protocol::HostCallRequest;
use crate::protocol::HostCallResponse;
use crate::protocol::ResultEnvelope;
use crate::protocol::RunRequest;

// COUPLING: Identical 9-byte frame header layout to `easyhub_exthost::frame::HEADER_BYTES`.
pub const HEADER_BYTES: usize = 9;

// WHY: Bounds frame memory allocation fail-closed (16 MiB accommodates bounded base64 images + JSON overhead).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub mod kind {
    pub const RUN: u8 = 1;
    pub const CANCEL: u8 = 2;
    pub const TOOL_RESULT: u8 = 3;
    pub const BYE: u8 = 5;
    pub const READY: u8 = 16;
    pub const TOOL_CALL: u8 = 17;
    pub const RESULT: u8 = 18;
}

/// Fail-closed framing error.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame shorter than its header")]
    Undersized,
    #[error("frame of {0} bytes exceeds limit {MAX_FRAME_BYTES}")]
    Oversized(usize),
    #[error("unknown frame kind {0}")]
    UnknownKind(u8),
    #[error("malformed frame body: {0}")]
    Body(String),
    #[error("stream ended inside a frame")]
    Truncated,
    #[error("frame I/O error: {0}")]
    Io(#[from] std::io::Error),
}

fn encode_raw(kind: u8, id: u32, body: &[u8]) -> Result<Bytes, FrameError> {
    let payload_len = 5usize.checked_add(body.len()).ok_or(FrameError::Oversized(usize::MAX))?;
    if payload_len > MAX_FRAME_BYTES {
        return Err(FrameError::Oversized(payload_len));
    }
    let mut out = BytesMut::with_capacity(4 + payload_len);
    out.extend_from_slice(&(payload_len as u32).to_be_bytes());
    out.extend_from_slice(&[kind]);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(body);
    Ok(out.freeze())
}

fn encode_json<T: Serialize>(kind: u8, id: u32, value: &T) -> Result<Bytes, FrameError> {
    let body = serde_json::to_vec(value).map_err(|e| FrameError::Body(e.to_string()))?;
    encode_raw(kind, id, &body)
}

pub fn encode_run(call_id: u32, request: &RunRequest) -> Result<Bytes, FrameError> {
    encode_json(kind::RUN, call_id, request)
}

pub fn encode_cancel(call_id: u32) -> Bytes {
    encode_raw(kind::CANCEL, call_id, &[]).expect("empty control frame fits within MAX_FRAME_BYTES")
}

pub fn encode_tool_result(host_call_id: u32, response: &HostCallResponse) -> Result<Bytes, FrameError> {
    encode_json(kind::TOOL_RESULT, host_call_id, response)
}

pub fn encode_bye() -> Bytes {
    encode_raw(kind::BYE, 0, &[]).expect("empty control frame fits within MAX_FRAME_BYTES")
}

pub fn encode_ready() -> Bytes {
    encode_raw(kind::READY, 0, &[]).expect("empty control frame fits within MAX_FRAME_BYTES")
}

pub fn encode_tool_call(host_call_id: u32, request: &HostCallRequest) -> Result<Bytes, FrameError> {
    encode_json(kind::TOOL_CALL, host_call_id, request)
}

pub fn encode_result(call_id: u32, envelope: &ResultEnvelope) -> Result<Bytes, FrameError> {
    encode_json(kind::RESULT, call_id, envelope)
}

/// Frames sent from host to worker.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HostToWorker {
    Run { call_id: u32, request: RunRequest },
    Cancel { call_id: u32 },
    ToolResult { host_call_id: u32, response: HostCallResponse },
    Bye,
}

/// Frames sent from worker to host.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WorkerToHost {
    Ready,
    ToolCall { host_call_id: u32, request: HostCallRequest },
    Result { call_id: u32, envelope: ResultEnvelope },
}

struct RawFrame {
    kind: u8,
    id: u32,
    body: Bytes,
}

impl HostToWorker {
    fn parse(raw: RawFrame) -> Result<Self, FrameError> {
        match raw.kind {
            kind::RUN => {
                let request: RunRequest = serde_json::from_slice(&raw.body).map_err(|e| FrameError::Body(e.to_string()))?;
                Ok(Self::Run { call_id: raw.id, request })
            }
            kind::CANCEL => Ok(Self::Cancel { call_id: raw.id }),
            kind::TOOL_RESULT => {
                let response: HostCallResponse = serde_json::from_slice(&raw.body).map_err(|e| FrameError::Body(e.to_string()))?;
                Ok(Self::ToolResult { host_call_id: raw.id, response })
            }
            kind::BYE => Ok(Self::Bye),
            other => Err(FrameError::UnknownKind(other)),
        }
    }
}

impl WorkerToHost {
    fn parse(raw: RawFrame) -> Result<Self, FrameError> {
        match raw.kind {
            kind::READY => Ok(Self::Ready),
            kind::TOOL_CALL => {
                let request: HostCallRequest = serde_json::from_slice(&raw.body).map_err(|e| FrameError::Body(e.to_string()))?;
                Ok(Self::ToolCall { host_call_id: raw.id, request })
            }
            kind::RESULT => {
                let envelope: ResultEnvelope = serde_json::from_slice(&raw.body).map_err(|e| FrameError::Body(e.to_string()))?;
                Ok(Self::Result { call_id: raw.id, envelope })
            }
            other => Err(FrameError::UnknownKind(other)),
        }
    }
}

/// Incremental non-blocking decoder used on the async host side over `ProcessEvent::Output` byte chunks.
#[derive(Default)]
pub struct WorkerFrameDecoder {
    buf: BytesMut,
}

impl WorkerFrameDecoder {
    pub fn new() -> Self {
        Self { buf: BytesMut::new() }
    }

    /// Appends incoming stdout bytes, failing closed if buffered unread data would exceed the frame cap.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), FrameError> {
        let next_len = self.buf.len().saturating_add(chunk.len());
        if next_len > MAX_FRAME_BYTES + HEADER_BYTES {
            return Err(FrameError::Oversized(next_len));
        }
        self.buf.extend_from_slice(chunk);
        Ok(())
    }

    /// Decodes the next complete frame if present.
    pub fn next_frame(&mut self) -> Result<Option<WorkerToHost>, FrameError> {
        let Some(raw) = take_raw(&mut self.buf)? else {
            return Ok(None);
        };
        WorkerToHost::parse(raw).map(Some)
    }

    /// Checks clean EOF (no trailing partial frame bytes).
    pub fn finish(&self) -> Result<(), FrameError> {
        if self.buf.is_empty() { Ok(()) } else { Err(FrameError::Truncated) }
    }
}

fn take_raw(buf: &mut BytesMut) -> Result<Option<RawFrame>, FrameError> {
    if buf.len() < 4 {
        return Ok(None);
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len < 5 {
        return Err(FrameError::Undersized);
    }
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::Oversized(len));
    }
    if buf.len() < 4 + len {
        return Ok(None);
    }
    buf.advance(4);
    let kind = buf.get_u8();
    let id = buf.get_u32();
    let body = buf.split_to(len - 5).freeze();
    Ok(Some(RawFrame { kind, id, body }))
}

/// Blocking frame reader for the dedicated worker process stdin loop.
pub fn read_host_frame<R: Read>(reader: &mut R) -> Result<Option<HostToWorker>, FrameError> {
    let mut len_buf = [0u8; 4];
    match read_exact_or_eof(reader, &mut len_buf)? {
        ExactOrEof::Eof => return Ok(None),
        ExactOrEof::Full => {}
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len < 5 {
        return Err(FrameError::Undersized);
    }
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::Oversized(len));
    }
    let mut rest = vec![0u8; len];
    reader.read_exact(&mut rest).map_err(|err| if err.kind() == std::io::ErrorKind::UnexpectedEof { FrameError::Truncated } else { FrameError::Io(err) })?;
    let kind = rest[0];
    let id = u32::from_be_bytes([rest[1], rest[2], rest[3], rest[4]]);
    let body = Bytes::from(rest[5..].to_vec());
    HostToWorker::parse(RawFrame { kind, id, body }).map(Some)
}

/// Writes one complete frame and flushes the stream.
pub fn write_frame<W: Write>(writer: &mut W, frame: &[u8]) -> Result<(), FrameError> {
    writer.write_all(frame)?;
    writer.flush()?;
    Ok(())
}

enum ExactOrEof {
    Full,
    Eof,
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<ExactOrEof, FrameError> {
    let mut offset = 0;
    while offset < buf.len() {
        match reader.read(&mut buf[offset..]) {
            Ok(0) => {
                return if offset == 0 { Ok(ExactOrEof::Eof) } else { Err(FrameError::Truncated) };
            }
            Ok(n) => offset += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FrameError::Io(err)),
        }
    }
    Ok(ExactOrEof::Full)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::protocol::ExecutionLimits;
    use crate::protocol::ScriptOutcome;

    #[test]
    fn roundtrips_worker_frames_split_byte_by_byte() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&encode_ready());
        wire.extend_from_slice(&encode_tool_call(7, &HostCallRequest { tool: "read".into(), args: json!({ "path": "a.rs" }) }).unwrap());
        wire.extend_from_slice(
            &encode_result(
                1,
                &ResultEnvelope {
                    ok: Some(ScriptOutcome {
                        blocks: Vec::new(),
                        return_value: Some(json!(42)),
                        exited: false,
                        store: BTreeMap::new(),
                        tool_calls: 1,
                        promise_jobs: 3,
                    }),
                    err: None,
                },
            )
            .unwrap(),
        );

        let mut decoder = WorkerFrameDecoder::new();
        let mut decoded = Vec::new();
        for b in &wire {
            decoder.push(&[*b]).unwrap();
            while let Some(frame) = decoder.next_frame().unwrap() {
                decoded.push(frame);
            }
        }
        decoder.finish().unwrap();
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0], WorkerToHost::Ready);
        assert!(matches!(&decoded[1], WorkerToHost::ToolCall { host_call_id: 7, request } if request.tool == "read"));
        assert!(matches!(&decoded[2], WorkerToHost::Result { call_id: 1, .. }));
    }

    #[test]
    fn rejects_undersized_oversized_unknown_and_truncated_frames() {
        let mut decoder = WorkerFrameDecoder::new();
        decoder.push(&[0, 0, 0, 2, 0, 0]).unwrap();
        assert!(matches!(decoder.next_frame(), Err(FrameError::Undersized)));

        let mut decoder = WorkerFrameDecoder::new();
        decoder.push(&((MAX_FRAME_BYTES as u32) + 1).to_be_bytes()).unwrap();
        assert!(matches!(decoder.next_frame(), Err(FrameError::Oversized(_))));

        let mut decoder = WorkerFrameDecoder::new();
        decoder.push(&encode_raw(99, 0, &[]).unwrap()).unwrap();
        assert!(matches!(decoder.next_frame(), Err(FrameError::UnknownKind(99))));

        let mut decoder = WorkerFrameDecoder::new();
        let full = encode_tool_call(1, &HostCallRequest { tool: "read".into(), args: json!({}) }).unwrap();
        decoder.push(&full[..full.len() - 2]).unwrap();
        assert_eq!(decoder.next_frame().unwrap(), None);
        assert!(matches!(decoder.finish(), Err(FrameError::Truncated)));
    }

    #[test]
    fn host_frame_reader_roundtrips_and_detects_eof() {
        let run = RunRequest { script: "return 1;".into(), tools: Vec::new(), initial_store: BTreeMap::new(), limits: ExecutionLimits::default() };
        let mut wire = Vec::new();
        wire.extend_from_slice(&encode_run(3, &run).unwrap());
        wire.extend_from_slice(&encode_tool_result(9, &HostCallResponse::ok(json!("ok"))).unwrap());
        wire.extend_from_slice(&encode_cancel(3));
        wire.extend_from_slice(&encode_bye());

        let mut cursor = std::io::Cursor::new(wire);
        assert!(matches!(read_host_frame(&mut cursor).unwrap(), Some(HostToWorker::Run { call_id: 3, .. })));
        assert!(matches!(read_host_frame(&mut cursor).unwrap(), Some(HostToWorker::ToolResult { host_call_id: 9, .. })));
        assert_eq!(read_host_frame(&mut cursor).unwrap(), Some(HostToWorker::Cancel { call_id: 3 }));
        assert_eq!(read_host_frame(&mut cursor).unwrap(), Some(HostToWorker::Bye));
        assert_eq!(read_host_frame(&mut cursor).unwrap(), None);
    }
}
