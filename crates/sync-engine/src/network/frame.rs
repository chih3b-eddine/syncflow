//! Messages and chunks on the wire.

use super::*;

pub(crate) struct FrameIo {
    stream: Box<dyn Stream>,
    pub(super) max_header: u32,
    /// The socket under `stream`, kept to change its timeout.
    socket: Option<TcpStream>,
}

impl FrameIo {
    pub(super) fn new(stream: Box<dyn Stream>, socket: Option<TcpStream>) -> Self {
        FrameIo {
            stream,
            max_header: MAX_HEADER_BYTES,
            socket,
        }
    }

    /// How long to wait for the other side's next message.
    pub(crate) fn set_read_timeout(&self, timeout: Duration) {
        if let Some(socket) = &self.socket {
            let _ = socket.set_read_timeout(Some(timeout));
        }
    }

    pub(crate) fn send_msg(&mut self, message: &Value) -> PeerResult<()> {
        let payload = serde_json::to_vec(message)?;
        let length = u32::try_from(payload.len())
            .map_err(|_| PeerError::Protocol("protocol header too large to send".to_string()))?;
        self.stream
            .write_all(&length.to_be_bytes())
            .and_then(|()| self.stream.write_all(&payload))
            .and_then(|()| self.stream.flush())
            .map_err(|err| PeerError::Protocol(format!("connection closed by peer: {err}")))
    }

    pub(crate) fn send_chunk(&mut self, path: &str, offset: u64, data: &[u8]) -> PeerResult<()> {
        self.send_msg(&json!({
            "type": "chunk",
            "path": path,
            "offset": offset,
            "length": data.len(),
        }))?;
        self.stream
            .write_all(data)
            .and_then(|()| self.stream.flush())
            .map_err(|err| PeerError::Protocol(format!("connection closed by peer: {err}")))
    }

    fn recv_exact(&mut self, count: usize) -> PeerResult<Vec<u8>> {
        let mut buffer = vec![0u8; count];
        self.stream
            .read_exact(&mut buffer)
            .map_err(|err| PeerError::Protocol(format!("connection closed by peer: {err}")))?;
        Ok(buffer)
    }

    pub(crate) fn recv_msg(&mut self) -> PeerResult<Value> {
        let header = self.recv_exact(4)?;
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        if length > self.max_header {
            return Err(PeerError::Protocol(format!(
                "oversized protocol header: {length} bytes"
            )));
        }
        let payload = self.recv_exact(length as usize)?;
        let message: Value = serde_json::from_slice(&payload)
            .map_err(|err| PeerError::Protocol(format!("invalid protocol header JSON: {err}")))?;
        if !message.is_object() {
            return Err(PeerError::Protocol(
                "protocol header is not a JSON object".to_string(),
            ));
        }
        Ok(message)
    }

    pub(crate) fn recv_chunk_data(&mut self, length: u64) -> PeerResult<Vec<u8>> {
        if length > MAX_CHUNK_BYTES {
            return Err(PeerError::Protocol(format!(
                "oversized chunk payload: {length} bytes"
            )));
        }
        self.recv_exact(length as usize)
    }
}

pub(crate) fn msg_type(message: &Value) -> &str {
    message.get("type").and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn msg_str<'a>(message: &'a Value, key: &str) -> &'a str {
    message.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn msg_u64(message: &Value, key: &str) -> Option<u64> {
    message.get(key).and_then(Value::as_u64)
}
