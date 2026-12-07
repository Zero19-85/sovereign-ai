//! Server-sent events: splits an HTTP byte stream into the payloads of its `data:` lines.

#[derive(Default)]
pub struct SseBuffer {
    buf: Vec<u8>,
}

impl SseBuffer {
    /// Adds bytes (chunks may split lines and even UTF-8 characters anywhere) and returns
    /// every complete `data:` payload, trimmed.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(data) = line.trim().strip_prefix("data:") {
                out.push(data.trim().to_string());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_survive_arbitrary_chunking() {
        let stream = "event: x\ndata: {\"t\":\"Hé\"}\n\ndata: [DONE]\n\n";
        let mut sse = SseBuffer::default();
        let mut all = Vec::new();
        for b in stream.as_bytes() {
            all.extend(sse.push(std::slice::from_ref(b)));
        }
        assert_eq!(all, vec!["{\"t\":\"Hé\"}".to_string(), "[DONE]".to_string()]);
    }
}
