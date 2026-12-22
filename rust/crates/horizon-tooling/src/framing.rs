use std::io::{self, Read, Write};

/// Maximum body size kept in reusable buffers after a large message.
pub const DEFAULT_KEEP_MOST_BYTES: usize = 1 << 20;

#[derive(Debug)]
pub enum FramingError {
    Io(io::Error),
    InvalidContentLength,
    MessageTooLarge,
}

impl std::fmt::Display for FramingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::InvalidContentLength => f.write_str("invalid Content-Length header"),
            Self::MessageTooLarge => f.write_str("framed message is too large"),
        }
    }
}

impl std::error::Error for FramingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for FramingError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Reads Content-Length framed messages from a byte stream.
///
/// Framing matches LSP/DAP style: Content-Length: N\r\n\r\n<body>.
/// The reader buffers input and can consume messages arriving in arbitrary chunks.
pub struct ContentLengthReader<R> {
    input: R,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    line: Vec<u8>,
    body: Vec<u8>,
    keep_most: usize,
}

impl<R: Read> ContentLengthReader<R> {
    pub fn new(input: R) -> Self {
        Self::with_buffer_size(input, 16 * 1024)
    }

    pub fn with_buffer_size(input: R, buffer_size: usize) -> Self {
        let size = buffer_size.max(128);
        Self {
            input,
            buffer: vec![0; size],
            start: 0,
            end: 0,
            line: Vec::with_capacity(256),
            body: Vec::new(),
            keep_most: DEFAULT_KEEP_MOST_BYTES,
        }
    }

    pub fn into_inner(self) -> R {
        self.input
    }

    pub fn get_ref(&self) -> &R {
        &self.input
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut self.input
    }

    /// Reads headers up to the blank line.
    ///
    /// Returns:
    /// - Ok(None) on EOF before a complete header block
    /// - Ok(Some(-1)) when no Content-Length header was present
    /// - Ok(Some(n)) for a parsed Content-Length
    pub fn read_headers(&mut self, over_blank_lines_first: bool) -> io::Result<Option<i64>> {
        let mut length: Option<i64> = None;
        loop {
            let Some(count) = self.read_line()? else {
                return Ok(None);
            };
            let mut n = count;
            while n > 0 && self.line[n - 1] == b'\r' {
                n -= 1;
            }
            if n == 0 {
                if over_blank_lines_first && length.is_none() {
                    continue;
                }
                return Ok(Some(length.unwrap_or(-1)));
            }
            if let Some(parsed) = parse_content_length(&self.line[..n]) {
                length = Some(parsed);
            }
        }
    }

    /// Reads a body of exactly length bytes.
    /// Returns Ok(None) on EOF before the body is fully read.
    pub fn read_body(&mut self, length: usize) -> io::Result<Option<&[u8]>> {
        if self.body.len() < length || self.body.len() > self.keep_most {
            let keep = self.body.len().min(self.keep_most).max(length);
            self.body = vec![0; keep];
        }
        if self.body.len() < length {
            self.body.resize(length, 0);
        }

        let buffered = (self.end - self.start).min(length);
        self.body[..buffered].copy_from_slice(&self.buffer[self.start..self.start + buffered]);
        self.start += buffered;

        let mut read = buffered;
        while read < length {
            let got = self.input.read(&mut self.body[read..length])?;
            if got == 0 {
                return Ok(None);
            }
            read += got;
        }
        Ok(Some(&self.body[..length]))
    }

    /// Reads one framed message. Returns Ok(None) on clean EOF.
    ///
    /// A missing Content-Length header is treated as an empty message body, matching
    /// the C# behavior where callers see length < 0 and use empty.
    pub fn read_message(&mut self, over_blank_lines_first: bool) -> io::Result<Option<Vec<u8>>> {
        let Some(length) = self.read_headers(over_blank_lines_first)? else {
            return Ok(None);
        };
        if length < 0 {
            return Ok(Some(Vec::new()));
        }
        let len = usize::try_from(length)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "content length too large"))?;
        let Some(body) = self.read_body(len)? else {
            return Ok(None);
        };
        Ok(Some(body.to_vec()))
    }

    fn read_line(&mut self) -> io::Result<Option<usize>> {
        self.line.clear();
        loop {
            if self.start == self.end {
                self.start = 0;
                self.end = self.input.read(&mut self.buffer)?;
                if self.end == 0 {
                    self.end = 0;
                    return Ok(None);
                }
            }

            let rest = &self.buffer[self.start..self.end];
            if let Some(feed) = rest.iter().position(|b| *b == b'\n') {
                self.line.extend_from_slice(&rest[..feed]);
                self.start += feed + 1;
                return Ok(Some(self.line.len()));
            }

            self.line.extend_from_slice(rest);
            self.start = self.end;
        }
    }
}

fn parse_content_length(header: &[u8]) -> Option<i64> {
    const NAME: &[u8] = b"content-length:";
    if header.len() < NAME.len() {
        return None;
    }
    for (i, expected) in NAME.iter().enumerate() {
        let mut b = header[i];
        if b.is_ascii_uppercase() {
            b |= 0x20;
        }
        if b != *expected {
            return None;
        }
    }

    let mut value = &header[NAME.len()..];
    while let Some((&b, rest)) = value.split_first() {
        if is_ascii_ws(b) {
            value = rest;
        } else {
            break;
        }
    }
    while let Some((&b, rest)) = value.split_last() {
        if is_ascii_ws(b) {
            value = rest;
        } else {
            break;
        }
    }
    if value.is_empty() {
        return None;
    }
    if value.iter().any(|b| !b.is_ascii_digit()) {
        return None;
    }
    // parse as i64, reject overflow/negative (digits only so negative impossible)
    let mut n: i64 = 0;
    for &b in value {
        let digit = (b - b'0') as i64;
        n = n.checked_mul(10)?.checked_add(digit)?;
    }
    if n < 0 { None } else { Some(n) }
}

fn is_ascii_ws(b: u8) -> bool {
    b == b' ' || b == b'\t' || b == b'\n' || b == b'\r' || b == 0x0c || b == 0x0b
}

/// Writes Content-Length framed JSON messages.
pub struct ContentLengthWriter<W> {
    output: W,
    body: Vec<u8>,
    keep_most: usize,
}

impl<W: Write> ContentLengthWriter<W> {
    pub fn new(output: W) -> Self {
        Self {
            output,
            body: Vec::with_capacity(4096),
            keep_most: DEFAULT_KEEP_MOST_BYTES,
        }
    }

    pub fn into_inner(self) -> W {
        self.output
    }

    pub fn get_ref(&self) -> &W {
        &self.output
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.output
    }

    /// Serializes a JSON value into the internal body buffer and returns the bytes.
    pub fn make(&mut self, message: &serde_json::Value) -> io::Result<&[u8]> {
        self.body.clear();
        serde_json::to_writer(&mut self.body, message)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(&self.body)
    }

    /// Serializes a serializable message into the internal body buffer.
    pub fn make_typed<T: serde::Serialize>(&mut self, message: &T) -> io::Result<&[u8]> {
        self.body.clear();
        serde_json::to_writer(&mut self.body, message)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(&self.body)
    }

    /// Writes the last message made by [Self::make] or [Self::make_typed].
    pub fn write(&mut self) -> io::Result<()> {
        let len = self.body.len();
        let mut header = [0u8; 64];
        let prefix = b"Content-Length: ";
        header[..prefix.len()].copy_from_slice(prefix);
        let mut n = len;
        // write decimal digits
        let mut digits = [0u8; 20];
        let mut digit_count = 0;
        if n == 0 {
            digits[0] = b'0';
            digit_count = 1;
        } else {
            while n > 0 {
                digits[digit_count] = b'0' + (n % 10) as u8;
                n /= 10;
                digit_count += 1;
            }
        }
        let mut pos = prefix.len();
        for i in (0..digit_count).rev() {
            header[pos] = digits[i];
            pos += 1;
        }
        header[pos..pos + 4].copy_from_slice(b"\r\n\r\n");
        pos += 4;
        self.output.write_all(&header[..pos])?;
        self.output.write_all(&self.body)?;
        self.output.flush()?;
        Ok(())
    }

    /// Releases oversized buffers after a large message.
    pub fn settle(&mut self) {
        if self.body.capacity() > self.keep_most {
            self.body = Vec::with_capacity(4096);
        }
    }

    /// Convenience: serialize and write a message in one call.
    pub fn write_message(&mut self, message: &serde_json::Value) -> io::Result<()> {
        self.make(message)?;
        let r = self.write();
        self.settle();
        r
    }
}

/// Reads a single framed JSON message from bytes (useful for tests/utilities).
pub fn read_framed_message(
    bytes: &[u8],
    over_blank_lines_first: bool,
) -> io::Result<Option<Vec<u8>>> {
    let mut reader = ContentLengthReader::new(io::Cursor::new(bytes));
    reader.read_message(over_blank_lines_first)
}

/// Encodes a JSON value as a Content-Length framed message.
pub fn encode_framed_message(message: &serde_json::Value) -> io::Result<Vec<u8>> {
    let body =
        serde_json::to_vec(message).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut out = Vec::with_capacity(body.len() + 32);
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.extend_from_slice(&body);
    Ok(out)
}
