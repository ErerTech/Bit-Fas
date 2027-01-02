//! A very small HTTP/1.1 client over the pinned TLS 1.3 connection.
//!
//! The bridge only talks to a Bit-Fast host it has just pinned through the QR
//! payload, and it needs three things from HTTP: small JSON requests, streamed
//! response bodies (a download must never be buffered in memory) and resumable
//! ranges. A full HTTP client crate would pull in its own TLS stack and its own
//! idea of certificate validation, which is exactly what pinning must control -
//! so the subset we need is implemented here.
//!
//! One request per connection: the client asks for `Connection: close`, reads
//! the response to the end and drops the socket. On a LAN the extra handshake
//! costs a millisecond or two and it removes all keep-alive state machines.

use std::net::SocketAddr;
use std::time::Duration;

use bitfast_core::tls::{connect_pinned, Fingerprint};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

use crate::error::{FfiError, Result};

/// Longest header line we accept. Real ones are well under 1 KiB.
const MAX_HEADER_LINE: usize = 8 * 1024;
/// Longest body we buffer for a JSON reply. File bodies are streamed instead.
const MAX_BUFFERED_BODY: usize = 8 * 1024 * 1024;

/// How the response body is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// No body (`204`, `HEAD`, `304`).
    Empty,
    /// `Content-Length: n`.
    Length(u64),
    /// `Transfer-Encoding: chunked`.
    Chunked,
    /// Read until the host closes the connection.
    UntilEof,
}

/// Response head plus the body reader.
pub struct Connection {
    reader: BufReader<TlsStream<TcpStream>>,
    status: u16,
    headers: Vec<(String, String)>,
    framing: Framing,
    chunk_remaining: u64,
    needs_crlf: bool,
}

impl Connection {
    /// HTTP status code.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// First value of a response header, matched case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Declared body length, when the host sent one.
    pub fn content_length(&self) -> Option<u64> {
        match self.framing {
            Framing::Length(length) => Some(length),
            _ => None,
        }
    }

    /// Read the next piece of the body. Returns `Ok(0)` at the end.
    ///
    /// Cancellation is the caller's job: the transfer loop checks its pause and
    /// cancel flags between calls, which keeps this reader free of policy.
    pub async fn next_chunk(&mut self, out: &mut [u8]) -> Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        match self.framing {
            Framing::Empty => Ok(0),
            Framing::UntilEof => {
                let read = self.reader.read(out).await?;
                Ok(read)
            }
            Framing::Length(remaining) => {
                if remaining == 0 {
                    return Ok(0);
                }
                let want = remaining.min(out.len() as u64) as usize;
                let read = self.reader.read(&mut out[..want]).await?;
                if read == 0 {
                    return Err(FfiError::Transport(
                        "the host closed the connection mid-file".to_string(),
                    ));
                }
                self.framing = Framing::Length(remaining - read as u64);
                Ok(read)
            }
            Framing::Chunked => self.next_chunked(out).await,
        }
    }

    async fn next_chunked(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.chunk_remaining == 0 {
            if self.needs_crlf {
                let mut crlf = [0u8; 2];
                self.reader.read_exact(&mut crlf).await?;
                self.needs_crlf = false;
            }
            let line = read_header_line(&mut self.reader).await?;
            let size_field = line.split(';').next().unwrap_or("").trim();
            let size = u64::from_str_radix(size_field, 16).map_err(|_| {
                FfiError::Host(format!(
                    "the host sent a malformed chunk size: {size_field}"
                ))
            })?;
            if size == 0 {
                // Trailer section: read lines until the empty one.
                loop {
                    let trailer = read_header_line(&mut self.reader).await?;
                    if trailer.is_empty() {
                        break;
                    }
                }
                self.framing = Framing::Empty;
                return Ok(0);
            }
            self.chunk_remaining = size;
        }

        let want = self.chunk_remaining.min(out.len() as u64) as usize;
        let read = self.reader.read(&mut out[..want]).await?;
        if read == 0 {
            return Err(FfiError::Transport(
                "the host closed the connection mid-file".to_string(),
            ));
        }
        self.chunk_remaining -= read as u64;
        if self.chunk_remaining == 0 {
            self.needs_crlf = true;
        }
        Ok(read)
    }

    /// Read the whole body into memory. Only used for JSON replies.
    pub async fn read_body(&mut self) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        let mut buffer = vec![0u8; 16 * 1024];
        loop {
            let read = self.next_chunk(&mut buffer).await?;
            if read == 0 {
                return Ok(body);
            }
            if body.len() + read > MAX_BUFFERED_BODY {
                return Err(FfiError::Host(
                    "the host sent a reply larger than this client will buffer".to_string(),
                ));
            }
            body.extend_from_slice(&buffer[..read]);
        }
    }
}

/// A pinned HTTP/1.1 client for one host.
pub struct HttpClient {
    address: SocketAddr,
    fingerprint: Fingerprint,
    host_header: String,
    timeout: Duration,
}

impl HttpClient {
    /// Build a client for a validated pairing payload.
    pub fn new(address: SocketAddr, fingerprint: Fingerprint, timeout: Duration) -> Self {
        Self {
            address,
            fingerprint,
            host_header: address.to_string(),
            timeout,
        }
    }

    /// Send one request and return the response head with its body reader.
    pub async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> Result<Connection> {
        let connect = tokio::time::timeout(
            self.timeout,
            connect_pinned(self.address, &self.fingerprint),
        )
        .await
        .map_err(|_| {
            FfiError::Transport(format!(
                "the host at {} did not answer within {:?}",
                self.address, self.timeout
            ))
        })?;
        let mut stream = connect?;

        let mut request = String::with_capacity(256);
        request.push_str(method);
        request.push(' ');
        request.push_str(path);
        request.push_str(" HTTP/1.1\r\nHost: ");
        request.push_str(&self.host_header);
        request.push_str("\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.push_str(name);
            request.push_str(": ");
            request.push_str(value);
            request.push_str("\r\n");
        }
        if let Some(body) = body {
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");

        let exchange = async {
            stream.write_all(request.as_bytes()).await?;
            if let Some(body) = body {
                stream.write_all(body).await?;
            }
            stream.flush().await?;

            let mut reader = BufReader::new(stream);
            let status_line = read_header_line(&mut reader).await?;
            let mut parts = status_line.splitn(3, ' ');
            let version = parts.next().unwrap_or_default();
            if !version.starts_with("HTTP/1.") {
                return Err(FfiError::Host(format!(
                    "the host did not speak HTTP: {status_line}"
                )));
            }
            let status: u16 = parts
                .next()
                .and_then(|code| code.parse().ok())
                .ok_or_else(|| FfiError::Host(format!("bad status line: {status_line}")))?;

            let mut headers = Vec::new();
            loop {
                let line = read_header_line(&mut reader).await?;
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    headers.push((name.trim().to_string(), value.trim().to_string()));
                }
            }

            let framing = framing_for(status, method, &headers);
            Ok(Connection {
                reader,
                status,
                headers,
                framing,
                chunk_remaining: 0,
                needs_crlf: false,
            })
        };

        tokio::time::timeout(self.timeout, exchange)
            .await
            .map_err(|_| FfiError::Transport("the host stopped answering".to_string()))?
    }

    /// Send a request and parse a JSON reply. Returns the status code as well.
    pub async fn request_json(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> Result<(u16, serde_json::Value, Option<String>)> {
        // A JSON body must be announced as JSON: the host's extractors reject a
        // body without the content type, and that refusal is not JSON either.
        // Chunk uploads use `send` directly, because those bodies are raw bytes.
        let mut request_headers: Vec<(&str, String)> = headers.to_vec();
        if body.is_some() {
            request_headers.push(("Content-Type", "application/json".to_string()));
        }
        let mut connection = self.send(method, path, &request_headers, body).await?;
        let status = connection.status();
        let set_cookie = connection.header("set-cookie").map(str::to_string);
        let raw = connection.read_body().await?;
        if raw.is_empty() {
            return Ok((status, serde_json::Value::Null, set_cookie));
        }
        match serde_json::from_slice(&raw) {
            Ok(value) => Ok((status, value, set_cookie)),
            Err(err) => Err(FfiError::Host(format!(
                "the host answered {status} with something that is not JSON: {err}"
            ))),
        }
    }
}

fn framing_for(status: u16, method: &str, headers: &[(String, String)]) -> Framing {
    if method.eq_ignore_ascii_case("HEAD") || status == 204 || status == 304 {
        return Framing::Empty;
    }
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            return Framing::Chunked;
        }
    }
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-length") {
            if let Ok(length) = value.trim().parse::<u64>() {
                return if length == 0 {
                    Framing::Empty
                } else {
                    Framing::Length(length)
                };
            }
        }
    }
    Framing::UntilEof
}

/// Read one CRLF-terminated line and return it without the terminator.
async fn read_header_line<R>(reader: &mut R) -> Result<String>
where
    R: AsyncBufRead + Unpin,
{
    let mut line = String::new();
    let read = reader.read_line(&mut line).await?;
    if read == 0 {
        return Err(FfiError::Transport(
            "the host closed the connection before replying".to_string(),
        ));
    }
    if line.len() > MAX_HEADER_LINE {
        return Err(FfiError::Host(
            "the host sent an oversized header".to_string(),
        ));
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}
