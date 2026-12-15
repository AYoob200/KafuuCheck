use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

pub async fn read_framed_message<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<String>> {
    let mut content_length: Option<usize> = None;
    let mut saw_any_header_line = false;

    loop {
        let mut line = String::new();
        let bytes_read = reader.read_line(&mut line).await?;
        if bytes_read == 0 {
            if !saw_any_header_line {
                return Ok(None);
            }
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading RPC frame headers",
            ));
        }

        saw_any_header_line = true;
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }

        if let Some((name, value)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                let parsed = value.trim().parse::<usize>().map_err(|e| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("invalid Content-Length header: {e}"),
                    )
                })?;
                if parsed > MAX_FRAME_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("Content-Length {parsed} exceeds max frame size {MAX_FRAME_BYTES}"),
                    ));
                }
                content_length = Some(parsed);
            }
        }
    }

    let len = content_length.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "missing Content-Length header",
        )
    })?;

    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;

    String::from_utf8(buf).map(Some).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("RPC frame payload is not valid UTF-8: {e}"),
        )
    })
}

pub async fn write_framed_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    json_payload: &str,
) -> std::io::Result<()> {
    let bytes = json_payload.as_bytes();
    let header = format!("Content-Length: {}\r\n\r\n", bytes.len());
    writer.write_all(header.as_bytes()).await?;
    writer.write_all(bytes).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn reads_and_writes_multibyte_utf8_frames_and_clean_eof() {
        let mut wire = Vec::new();
        let msg1 =
            r#"{"jsonrpc":"2.0","id":1,"method":"test","params":{"route":"/api/café/注文"}}"#;
        let msg2 = r#"{"jsonrpc":"2.0","id":2,"method":"engine/ping"}"#;

        write_framed_message(&mut wire, msg1).await.unwrap();
        // Also prepend an extra Content-Type header manually before msg2
        let msg2_bytes = msg2.as_bytes();
        let extra = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            msg2_bytes.len(),
            msg2
        );
        wire.extend_from_slice(extra.as_bytes());

        let mut reader = BufReader::new(&wire[..]);
        let r1 = read_framed_message(&mut reader).await.unwrap();
        assert_eq!(r1.as_deref(), Some(msg1));

        let r2 = read_framed_message(&mut reader).await.unwrap();
        assert_eq!(r2.as_deref(), Some(msg2));

        let eof = read_framed_message(&mut reader).await.unwrap();
        assert_eq!(eof, None);
    }

    #[tokio::test]
    async fn rejects_oversized_content_length_without_allocating() {
        let payload = b"Content-Length: 999999999\r\n\r\n{}";
        let mut reader = BufReader::new(&payload[..]);
        let err = read_framed_message(&mut reader).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }
}
