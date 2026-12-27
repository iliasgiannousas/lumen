use std::io::{self, BufRead, Read, Write};

pub const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 16 * 1024;
const MAX_HEADER_COUNT: usize = 64;

pub fn write_message<W: Write>(writer: &mut W, json_bytes: &[u8]) -> io::Result<()> {
    if json_bytes.len() > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "LSP message length {} exceeds MAX_MESSAGE_BYTES ({MAX_MESSAGE_BYTES})",
                json_bytes.len()
            ),
        ));
    }
    let header = format!("Content-Length: {}\r\n\r\n", json_bytes.len());
    writer.write_all(header.as_bytes())?;
    writer.write_all(json_bytes)?;
    writer.flush()
}

fn read_header_line_buffered<R: BufRead>(
    reader: &mut R,
    line_buf: &mut Vec<u8>,
) -> io::Result<bool> {
    line_buf.clear();
    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if available.is_empty() {
            return Ok(false);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if line_buf.len() + pos > MAX_HEADER_LINE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "LSP header line exceeds maximum length",
                ));
            }
            line_buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            return Ok(true);
        }
        let len = available.len();
        if line_buf.len() + len > MAX_HEADER_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "LSP header line exceeds maximum length",
            ));
        }
        line_buf.extend_from_slice(available);
        reader.consume(len);
    }
}

pub fn read_message<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut content_length: Option<usize> = None;
    let mut any_header_bytes = false;
    let mut header_count = 0usize;
    let mut line_buf = Vec::new();

    loop {
        line_buf.clear();
        let mut byte = [0u8; 1];

        loop {
            match reader.read(&mut byte) {
                Ok(0) => {
                    if !any_header_bytes && line_buf.is_empty() {
                        return Ok(None);
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "unexpected EOF while reading LSP headers",
                    ));
                }
                Ok(_) => {
                    any_header_bytes = true;
                    if byte[0] == b'\n' {
                        break;
                    }
                    if line_buf.len() >= MAX_HEADER_LINE_BYTES {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "LSP header line exceeds maximum length",
                        ));
                    }
                    line_buf.push(byte[0]);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }

        if parse_header_line(&line_buf, &mut header_count, &mut content_length)?.is_none() {
            break;
        }
    }

    let len = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
    })?;

    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

fn parse_header_line(
    line_buf: &[u8],
    header_count: &mut usize,
    content_length: &mut Option<usize>,
) -> io::Result<Option<()>> {
    let line = std::str::from_utf8(line_buf)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "LSP header is not valid UTF-8"))?;
    let trimmed = line.strip_suffix('\r').unwrap_or(line);

    if trimmed.is_empty() {
        return Ok(None);
    }

    *header_count += 1;
    if *header_count > MAX_HEADER_COUNT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "too many LSP headers",
        ));
    }

    let (name, value) = trimmed
        .split_once(':')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed LSP header line"))?;

    if name.trim().eq_ignore_ascii_case("content-length") {
        let parsed = value.trim().parse::<usize>().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid or overflowing Content-Length header",
            )
        })?;
        if parsed == 0 || parsed > MAX_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Content-Length {parsed} out of allowed bounds"),
            ));
        }
        if let Some(prev) = *content_length
            && prev != parsed
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "conflicting Content-Length headers",
            ));
        }
        *content_length = Some(parsed);
    }
    Ok(Some(()))
}

pub fn read_message_buffered<R: BufRead>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut content_length: Option<usize> = None;
    let mut any_header_bytes = false;
    let mut header_count = 0usize;
    let mut line_buf = Vec::new();

    loop {
        if !read_header_line_buffered(reader, &mut line_buf)? {
            if !any_header_bytes && line_buf.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading LSP headers",
            ));
        }
        any_header_bytes = true;

        if parse_header_line(&line_buf, &mut header_count, &mut content_length)?.is_none() {
            break;
        }
    }

    let len = content_length.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header")
    })?;

    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct OneByteReader<R> {
        inner: R,
    }

    impl<R: Read> Read for OneByteReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            self.inner.read(&mut buf[..1])
        }
    }

    #[test]
    fn write_and_read_roundtrip_with_utf8_byte_length() {
        let payload = r#"{"jsonrpc":"2.0","method":"test","params":{"msg":"café 🦀 日本語"}}"#;
        assert_ne!(payload.len(), payload.chars().count());

        let mut wire = Vec::new();
        write_message(&mut wire, payload.as_bytes()).unwrap();

        let expected_prefix = format!("Content-Length: {}\r\n\r\n", payload.len());
        assert!(wire.starts_with(expected_prefix.as_bytes()));

        let mut cursor = Cursor::new(wire);
        let read_back = read_message(&mut cursor).unwrap().unwrap();
        assert_eq!(read_back, payload.as_bytes());
        assert_eq!(read_message(&mut cursor).unwrap(), None);
    }

    #[test]
    fn read_handles_partial_one_byte_reads_and_multiple_messages() {
        let msg1 = br#"{"id":1,"method":"initialize"}"#;
        let msg2 = br#"{"id":2,"result":null}"#;
        let mut wire = Vec::new();
        write_message(&mut wire, msg1).unwrap();
        write_message(&mut wire, msg2).unwrap();

        let mut reader = OneByteReader {
            inner: Cursor::new(wire),
        };
        assert_eq!(read_message(&mut reader).unwrap().unwrap(), msg1);
        assert_eq!(read_message(&mut reader).unwrap().unwrap(), msg2);
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }

    #[test]
    fn read_accepts_case_insensitive_and_optional_headers() {
        let body = br#"{"jsonrpc":"2.0"}"#;
        let raw = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\nX-Custom: ok\r\n\r\n",
            body.len()
        );
        let mut wire = raw.into_bytes();
        wire.extend_from_slice(body);

        let mut cursor = Cursor::new(wire);
        assert_eq!(read_message(&mut cursor).unwrap().unwrap(), body);
    }

    #[test]
    fn read_rejects_truncated_and_invalid_headers() {
        // Clean EOF on empty stream.
        let mut empty = Cursor::new(Vec::<u8>::new());
        assert_eq!(read_message(&mut empty).unwrap(), None);

        // Truncated mid-header -> UnexpectedEof.
        let mut mid_header = Cursor::new(b"Content-Length: 10\r\n".to_vec());
        let err = read_message(&mut mid_header).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

        // Truncated mid-body -> UnexpectedEof.
        let mut mid_body = Cursor::new(b"Content-Length: 10\r\n\r\nabc".to_vec());
        let err = read_message(&mut mid_body).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

        // Missing Content-Length -> InvalidData.
        let mut missing = Cursor::new(b"Content-Type: text/plain\r\n\r\n{}".to_vec());
        let err = read_message(&mut missing).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        // Non-numeric Content-Length -> InvalidData.
        let mut non_num = Cursor::new(b"Content-Length: abc\r\n\r\n".to_vec());
        let err = read_message(&mut non_num).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        // Zero Content-Length -> InvalidData.
        let mut zero = Cursor::new(b"Content-Length: 0\r\n\r\n".to_vec());
        let err = read_message(&mut zero).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        // Too large Content-Length -> InvalidData.
        let huge = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE_BYTES + 1);
        let mut too_big = Cursor::new(huge.into_bytes());
        let err = read_message(&mut too_big).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
