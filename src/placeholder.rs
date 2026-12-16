//! A Switch game may name its server with `%` where the environment goes (`api.hac.%.example.srv.nintendo.net`):
//! the console fills it in when it looks the name up, and the name goes out in the request as written. An HTTP/2
//! library refuses such a name as a malformed `:authority` and drops the request before any service sees it.
//! [`Filled`] sits under the HTTP/2 server and rewrites each header block the client sends, with the environment
//! in place of the `%`. Everything else passes through byte for byte.

use std::pin::Pin;
use std::task::{Context, Poll};

use loona_hpack::Decoder;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The environment this server stands for.
const ENVIRONMENT: &str = "lp1";
const PREFACE: usize = 24;
const HEADERS: u8 = 1;
const CONTINUATION: u8 = 9;
const END_STREAM: u8 = 0x1;
const END_HEADERS: u8 = 0x4;
const PADDED: u8 = 0x8;
const PRIORITY: u8 = 0x20;
/// The largest frame a client may send before the server allows more, which it never does.
const FRAME: usize = 16_384;

pub struct Filled<S> {
    inner: S,
    /// Bytes read and not yet understood.
    raw: Vec<u8>,
    /// Bytes ready for the reader.
    out: Vec<u8>,
    at: usize,
    preface: usize,
    block: Option<Block>,
    decoder: Decoder<'static>,
    /// A header block that did not decode: from then on the bytes pass as they are.
    plain: bool,
}

struct Block {
    stream: [u8; 4],
    end_stream: bool,
    fragment: Vec<u8>,
    /// The frames as they arrived, to pass on if the block does not decode.
    original: Vec<u8>,
}

impl<S> Filled<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            raw: Vec::new(),
            out: Vec::new(),
            at: 0,
            preface: PREFACE,
            block: None,
            decoder: Decoder::new(),
            plain: false,
        }
    }

    /// Moves every whole frame in `raw` to `out`.
    fn sort(&mut self) {
        if self.plain {
            self.out.append(&mut self.raw);
            return;
        }
        if self.preface > 0 {
            let take = self.preface.min(self.raw.len());
            self.out.extend(self.raw.drain(..take));
            self.preface -= take;
        }
        while self.raw.len() >= 9 {
            let length = u32::from_be_bytes([0, self.raw[0], self.raw[1], self.raw[2]]) as usize;
            if self.raw.len() < 9 + length {
                break;
            }
            let frame: Vec<u8> = self.raw.drain(..9 + length).collect();
            let (kind, flags) = (frame[3], frame[4]);
            let payload = &frame[9..];
            let fragment = match (kind, &self.block) {
                (HEADERS, None) => fragment(payload, flags),
                (CONTINUATION, Some(_)) => Some(payload),
                _ => None,
            };
            let Some(fragment) = fragment else {
                // Not part of a header block (or one out of order, which the HTTP/2 library will refuse).
                if let Some(block) = self.block.take() {
                    self.out.extend(block.original);
                }
                self.out.extend(frame);
                continue;
            };
            let block = self.block.get_or_insert_with(|| Block {
                stream: [frame[5], frame[6], frame[7], frame[8]],
                end_stream: flags & END_STREAM != 0,
                fragment: Vec::new(),
                original: Vec::new(),
            });
            block.fragment.extend_from_slice(fragment);
            block.original.extend_from_slice(&frame);
            if flags & END_HEADERS == 0 {
                continue;
            }
            let block = self.block.take().expect("the block was just filled");
            match self.decoder.decode(&block.fragment) {
                Ok(fields) => write_block(&mut self.out, &block, &fields),
                Err(e) => {
                    log::debug!(
                        "a header block did not decode ({e:?}), passing the bytes on as they are"
                    );
                    self.out.extend(block.original);
                    self.plain = true;
                    self.out.append(&mut self.raw);
                    return;
                }
            }
        }
    }
}

/// The header block fragment of a HEADERS frame, without its padding and priority.
fn fragment(payload: &[u8], flags: u8) -> Option<&[u8]> {
    let mut rest = payload;
    if flags & PADDED != 0 {
        let (&padding, after) = rest.split_first()?;
        rest = after.get(..after.len().checked_sub(padding as usize)?)?;
    }
    if flags & PRIORITY != 0 {
        rest = rest.get(5..)?;
    }
    Some(rest)
}

/// The fields as one header block that names nothing in a table, cut into frames.
fn write_block(out: &mut Vec<u8>, block: &Block, fields: &[(Vec<u8>, Vec<u8>)]) {
    let mut encoded = Vec::new();
    for (name, value) in fields {
        let filled;
        let value = if name == b":authority" && value.contains(&b'%') {
            filled = String::from_utf8_lossy(value)
                .replace('%', ENVIRONMENT)
                .into_bytes();
            &filled
        } else {
            value
        };
        encoded.push(0); // a literal field, not indexed, with its name written out
        string(&mut encoded, name);
        string(&mut encoded, value);
    }
    let mut pieces = encoded.chunks(FRAME).peekable();
    let mut first = true;
    if pieces.peek().is_none() {
        frame(out, HEADERS, END_HEADERS | end(block), block.stream, &[]);
    }
    while let Some(piece) = pieces.next() {
        let last = if pieces.peek().is_none() {
            END_HEADERS
        } else {
            0
        };
        if first {
            frame(out, HEADERS, last | end(block), block.stream, piece);
        } else {
            frame(out, CONTINUATION, last, block.stream, piece);
        }
        first = false;
    }
}

fn end(block: &Block) -> u8 {
    if block.end_stream { END_STREAM } else { 0 }
}

fn frame(out: &mut Vec<u8>, kind: u8, flags: u8, stream: [u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&stream);
    out.extend_from_slice(payload);
}

/// A string as HPACK writes it without Huffman coding: its length in a 7-bit prefix, then its bytes.
fn string(out: &mut Vec<u8>, bytes: &[u8]) {
    let mut length = bytes.len();
    if length < 127 {
        out.push(length as u8);
    } else {
        out.push(127);
        length -= 127;
        while length >= 128 {
            out.push((length % 128) as u8 | 0x80);
            length /= 128;
        }
        out.push(length as u8);
    }
    out.extend_from_slice(bytes);
}

impl<S: AsyncRead + Unpin> AsyncRead for Filled<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.at < this.out.len() {
                let take = (this.out.len() - this.at).min(buf.remaining());
                buf.put_slice(&this.out[this.at..this.at + take]);
                this.at += take;
                if this.at == this.out.len() {
                    this.out.clear();
                    this.at = 0;
                }
                return Poll::Ready(Ok(()));
            }
            let mut space = [0u8; 8192];
            let mut read = ReadBuf::new(&mut space);
            match Pin::new(&mut this.inner).poll_read(cx, &mut read) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => {}
            }
            if read.filled().is_empty() {
                // The client is gone: whatever is left over goes on as it is, then the end.
                if this.raw.is_empty() {
                    return Poll::Ready(Ok(()));
                }
                this.out.append(&mut this.raw);
                continue;
            }
            this.raw.extend_from_slice(read.filled());
            this.sort();
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Filled<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn block(fields: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, value) in fields {
            out.push(0x40); // a literal field the client adds to its table
            string(&mut out, name.as_bytes());
            string(&mut out, value.as_bytes());
        }
        out
    }

    async fn through(sent: Vec<u8>) -> Vec<u8> {
        let (mut client, server) = tokio::io::duplex(1 << 16);
        client.write_all(&sent).await.unwrap();
        drop(client);
        let mut all = Vec::new();
        Filled::new(server).read_to_end(&mut all).await.unwrap();
        all
    }

    #[tokio::test]
    async fn a_placeholder_in_the_host_name_is_filled_in() {
        let mut sent = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        frame(&mut sent, 4, 0, [0; 4], &[]);
        let fields = block(&[
            (":method", "POST"),
            (":path", "/api/v1/things"),
            (":scheme", "https"),
            (":authority", "api.hac.%.example.srv.nintendo.net"),
            ("content-type", "application/x-msgpack"),
        ]);
        // Cut in two, as a HEADERS frame with padding and a CONTINUATION.
        let mut first = vec![2];
        first.extend_from_slice(&fields[..10]);
        first.extend_from_slice(&[0, 0]);
        frame(&mut sent, HEADERS, PADDED, [0, 0, 0, 1], &first);
        frame(
            &mut sent,
            CONTINUATION,
            END_HEADERS,
            [0, 0, 0, 1],
            &fields[10..],
        );
        frame(&mut sent, 0, END_STREAM, [0, 0, 0, 1], b"body");

        let got = through(sent).await;
        assert_eq!(&got[..PREFACE], b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
        assert_eq!(&got[PREFACE..PREFACE + 9], &[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        let headers = &got[PREFACE + 9..];
        let length = u32::from_be_bytes([0, headers[0], headers[1], headers[2]]) as usize;
        assert_eq!((headers[3], headers[4]), (HEADERS, END_HEADERS));
        let decoded = Decoder::new().decode(&headers[9..9 + length]).unwrap();
        let authority = decoded.iter().find(|(name, _)| name == b":authority");
        assert_eq!(
            authority.unwrap().1,
            b"api.hac.lp1.example.srv.nintendo.net"
        );
        assert_eq!(decoded.len(), 5);
        assert_eq!(
            &headers[9 + length..],
            &[0, 0, 4, 0, 1, 0, 0, 0, 1, b'b', b'o', b'd', b'y']
        );
    }

    #[tokio::test]
    async fn a_second_request_still_reads_the_clients_table() {
        let mut sent = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        let fields = block(&[(":authority", "a.%.example.net"), (":path", "/one")]);
        frame(
            &mut sent,
            HEADERS,
            END_HEADERS | END_STREAM,
            [0, 0, 0, 1],
            &fields,
        );
        // 0xbe and 0xbf: the two fields the first block added to the client's table, newest first.
        frame(
            &mut sent,
            HEADERS,
            END_HEADERS | END_STREAM,
            [0, 0, 0, 3],
            &[0xbf, 0xbe],
        );
        let got = through(sent).await;
        let first = &got[PREFACE..];
        let length = u32::from_be_bytes([0, first[0], first[1], first[2]]) as usize;
        let second = &first[9 + length..];
        let length = u32::from_be_bytes([0, second[0], second[1], second[2]]) as usize;
        assert_eq!(second[4], END_HEADERS | END_STREAM);
        // Decoded with an empty table: the rewritten block stands on its own.
        let decoded = Decoder::new().decode(&second[9..9 + length]).unwrap();
        assert_eq!(
            decoded[0],
            (b":authority".to_vec(), b"a.lp1.example.net".to_vec())
        );
        assert_eq!(decoded[1], (b":path".to_vec(), b"/one".to_vec()));
    }

    #[tokio::test]
    async fn bytes_that_are_not_http2_pass_untouched() {
        let mut sent = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        frame(
            &mut sent,
            HEADERS,
            END_HEADERS,
            [0, 0, 0, 1],
            &[0xff, 0xff, 0xff],
        );
        frame(&mut sent, 0, 0, [0, 0, 0, 1], b"x");
        sent.extend_from_slice(&[1, 2, 3]);
        assert_eq!(through(sent.clone()).await, sent);
    }
}
