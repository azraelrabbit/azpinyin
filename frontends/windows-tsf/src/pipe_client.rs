use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};

use azpinyin_proto::{DaemonRequest, DaemonResponse, WINDOWS_PIPE_NAME};

/// Persistent, auto-reconnecting Windows Named Pipe client.
/// Never blocks or crashes the host app if `azpinyin-daemon` is offline or restarting.
pub struct PipeClient {
    conn: Option<File>,
}

impl PipeClient {
    pub fn new() -> Self {
        Self { conn: None }
    }

    pub fn send(&mut self, req: &DaemonRequest) -> Option<DaemonResponse> {
        let payload = req.encode_line();

        // Try existing connection first, reconnect once on broken pipe
        for _ in 0..2 {
            if self.conn.is_none() {
                self.conn = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(WINDOWS_PIPE_NAME)
                    .ok();
            }
            let Some(file) = self.conn.as_mut() else {
                return None;
            };
            if file.write_all(payload.as_bytes()).is_err() || file.flush().is_err() {
                self.conn = None;
                continue;
            }
            let mut reader = BufReader::new(file);
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(n) if n > 0 => {
                    return DaemonResponse::decode_line(&line);
                }
                _ => {
                    self.conn = None;
                }
            }
        }
        None
    }

    pub fn disconnect(&mut self) {
        self.conn = None;
    }
}
