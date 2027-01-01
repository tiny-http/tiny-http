use std::io::Error as IoError;
use std::io::{self, Cursor, ErrorKind, Read, Write};

use std::fmt;
use std::net::SocketAddr;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use crate::util::{EqualReader, FusedReader};
use crate::{HTTPVersion, Header, Method, Response, StatusCode};
use chunked_transfer::Decoder;

/// Represents an HTTP request made by a client.
///
/// A `Request` object is what is produced by the server, and is your what
/// your code must analyse and answer.
///
/// This object implements the `Send` trait, therefore you can dispatch your requests to
/// worker threads.
///
/// # Pipelining
///
/// If a client sends multiple requests in a row (without waiting for the response), then you will
/// get multiple `Request` objects simultaneously. This is called *requests pipelining*.
/// Tiny-http automatically reorders the responses so that you don't need to worry about the order
/// in which you call `respond` or `into_writer`.
///
/// This mechanic is disabled if:
///
///  - The body of a request is large enough (handling requires pipelining requires storing the
///    body of the request in a buffer ; if the body is too big, tiny-http will avoid doing that)
///  - A request sends a `Expect: 100-continue` header (which means that the client waits to
///    know whether its body will be processed before sending it)
///  - A request sends a `Connection: close` header or `Connection: upgrade` header (used for
///    websockets), which indicates that this is the last request that will be received on this
///    connection
///
/// # Automatic cleanup
///
/// If a `Request` object is destroyed without `into_writer` or `respond` being called,
/// an empty response with a 500 status code (internal server error) will automatically be
/// sent back to the client.
/// This means that if your code fails during the handling of a request, this "internal server
/// error" response will automatically be sent during the stack unwinding.
///
/// # Testing
///
/// If you want to build fake requests to test your server, use [`TestRequest`](crate::test::TestRequest).
pub struct Request {
    // where to read the body from
    data_reader: Option<Box<dyn Read + Send + 'static>>,

    // if this writer is empty, then the request has been answered
    response_writer: Option<Box<dyn Write + Send + 'static>>,

    remote_addr: Option<SocketAddr>,

    // true if HTTPS, false if HTTP
    secure: bool,

    method: Method,

    path: String,

    http_version: HTTPVersion,

    headers: Vec<Header>,

    body_length: Option<usize>,

    // true if a `100 Continue` response must be sent when `as_reader()` is called
    must_send_continue: bool,

    // If Some, a message must be sent after responding
    notify_when_responded: Option<Sender<()>>,
}

struct NotifyOnDrop<R> {
    sender: Sender<()>,
    inner: R,
}

impl<R: Read> Read for NotifyOnDrop<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}
impl<R: Write> Write for NotifyOnDrop<R> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
impl<R> Drop for NotifyOnDrop<R> {
    fn drop(&mut self) {
        let _ = self.sender.send(());
    }
}

/// How much of a chunked body that the application didn't read is skipped when the request is
/// dropped. A longer body closes the connection instead, so that a client can't keep the thread
/// that dropped the request busy.
const CHUNKED_BODY_SKIP_LIMIT: usize = 256 * 1024;

/// Reads a chunked body, and makes sure that no part of it is parsed as the next request.
///
/// When dropped, it reads what is left of the body, as `EqualReader` does for a body with a
/// `Content-Length`. If the body can't be read to its end, because the decoder failed or more
/// than `CHUNKED_BODY_SKIP_LIMIT` bytes were left, the next request's position in the stream is
/// unknown: it then sets `close_connection`, and no more requests are read from the connection.
struct ChunkedBody<R: Read> {
    decoder: Decoder<R>,
    state: ChunkedBodyState,
    close_connection: Arc<AtomicBool>,
    // False while a client that sent `Expect: 100-continue` may still be waiting for the
    // `100 Continue` before it sends the body: skipping the body then would wait for data that
    // may never come, so the connection is closed instead. Reading the body sends the response.
    may_skip: bool,
}

#[derive(Clone, Copy)]
enum ChunkedBodyState {
    Reading,
    // The decoder returned the end of the body. It isn't read again: an older decoder would read
    // the next request as another body.
    Finished,
    // The decoder failed: where it stopped in the stream is unknown.
    Failed(ErrorKind),
}

impl<R: Read> ChunkedBody<R> {
    fn new(decoder: Decoder<R>, close_connection: Arc<AtomicBool>, expects_continue: bool) -> Self {
        ChunkedBody {
            decoder,
            state: ChunkedBodyState::Reading,
            close_connection,
            may_skip: !expects_continue,
        }
    }

    fn fail(&mut self, kind: ErrorKind) {
        self.state = ChunkedBodyState::Failed(kind);
        self.close_connection.store(true, Ordering::Release);
    }
}

impl<R: Read> Read for ChunkedBody<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.may_skip = true;
        match self.state {
            ChunkedBodyState::Reading => {}
            ChunkedBodyState::Finished => return Ok(0),
            ChunkedBodyState::Failed(kind) => {
                return Err(IoError::new(kind, "the chunked body could not be read"))
            }
        }
        if buf.is_empty() {
            return Ok(0);
        }

        match self.decoder.read(buf) {
            Ok(0) => {
                self.state = ChunkedBodyState::Finished;
                Ok(0)
            }
            Ok(read) => Ok(read),
            Err(err) if err.kind() == ErrorKind::Interrupted => Err(err),
            Err(err) => {
                self.fail(err.kind());
                Err(err)
            }
        }
    }
}

impl<R: Read> Drop for ChunkedBody<R> {
    fn drop(&mut self) {
        let mut buf = [0u8; 8192];
        let mut skipped = 0;

        while let ChunkedBodyState::Reading = self.state {
            if !self.may_skip || skipped > CHUNKED_BODY_SKIP_LIMIT {
                self.fail(ErrorKind::Other);
                break;
            }
            // an error other than `Interrupted` ends the loop by setting `Failed`
            if let Ok(read) = self.read(&mut buf) {
                skipped += read;
            }
        }
    }
}

/// Error that can happen when building a `Request` object.
#[derive(Debug)]
pub enum RequestCreationError {
    /// The client sent an `Expect` header that was not recognized by tiny-http.
    ExpectationFailed,

    /// The `Transfer-Encoding` and `Content-Length` headers don't determine where the body ends,
    /// for example because the final transfer coding isn't `chunked` or both headers are present.
    InvalidFraming,

    /// Error while reading data from the socket during the creation of the `Request`.
    CreationIoError(IoError),
}

impl From<IoError> for RequestCreationError {
    fn from(err: IoError) -> RequestCreationError {
        RequestCreationError::CreationIoError(err)
    }
}

/// Builds a new request.
///
/// After the request line and headers have been read from the socket, a new `Request` object
/// is built.
///
/// You must pass a `Read` that will allow the `Request` object to read from the incoming data.
/// It is the responsibility of the `Request` to read only the data of the request and not further.
///
/// The `Write` object will be used by the `Request` to write the response.
#[allow(clippy::too_many_arguments)]
pub fn new_request<R, W>(
    secure: bool,
    method: Method,
    path: String,
    version: HTTPVersion,
    headers: Vec<Header>,
    remote_addr: Option<SocketAddr>,
    mut source_data: R,
    writer: W,
    close_connection: Arc<AtomicBool>,
) -> Result<Request, RequestCreationError>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    // Work out where the body ends. A proxy in front of us must agree with us on this, or a
    // client can hide a second request inside the body of the first (CVE-2026-66752), so requests
    // whose framing is ambiguous are rejected, as RFC 9112 section 6 requires.
    let (has_transfer_encoding, content_length) = body_framing(&version, &headers)?;

    // true if the client sent a `Expect: 100-continue` header
    let expects_continue = {
        match headers
            .iter()
            .find(|h: &&Header| h.field.equiv("Expect"))
            .map(|h| h.value.as_str())
        {
            None => false,
            Some(v) if v.eq_ignore_ascii_case("100-continue") => true,
            _ => return Err(RequestCreationError::ExpectationFailed),
        }
    };

    // true if the client sent a `Connection: upgrade` header
    let connection_upgrade = {
        match headers
            .iter()
            .find(|h: &&Header| h.field.equiv("Connection"))
            .map(|h| h.value.as_str())
        {
            Some(v) if v.to_ascii_lowercase().contains("upgrade") => true,
            _ => false,
        }
    };

    // we wrap `source_data` around a reading whose nature depends on the transfer-encoding and
    // content-length headers
    let reader = if connection_upgrade {
        // if we have a `Connection: upgrade`, always keeping the whole reader
        Box::new(source_data) as Box<dyn Read + Send + 'static>
    } else if let Some(content_length) = content_length {
        if content_length == 0 {
            Box::new(io::empty()) as Box<dyn Read + Send + 'static>
        } else if content_length <= 1024 && !expects_continue {
            // if the content-length is small enough, we just read everything into a buffer

            let mut buffer = vec![0; content_length];
            let mut offset = 0;

            while offset != content_length {
                let read = source_data.read(&mut buffer[offset..])?;
                if read == 0 {
                    // the socket returned EOF, but we were before the expected content-length
                    // aborting
                    let info = "Connection has been closed before we received enough data";
                    let err = IoError::new(ErrorKind::ConnectionAborted, info);
                    return Err(RequestCreationError::CreationIoError(err));
                }

                offset += read;
            }

            Box::new(Cursor::new(buffer)) as Box<dyn Read + Send + 'static>
        } else {
            let (data_reader, _) = EqualReader::new(source_data, content_length); // TODO:
            Box::new(FusedReader::new(data_reader)) as Box<dyn Read + Send + 'static>
        }
    } else if has_transfer_encoding {
        // `body_framing` checked that the final transfer coding is chunked
        let body = ChunkedBody::new(
            Decoder::new(source_data),
            close_connection,
            expects_continue,
        );
        Box::new(FusedReader::new(body)) as Box<dyn Read + Send + 'static>
    } else {
        // if we have neither a Content-Length nor a Transfer-Encoding,
        // assuming that we have no data
        // TODO: could also be multipart/byteranges
        Box::new(io::empty()) as Box<dyn Read + Send + 'static>
    };

    Ok(Request {
        data_reader: Some(reader),
        response_writer: Some(Box::new(writer) as Box<dyn Write + Send + 'static>),
        remote_addr,
        secure,
        method,
        path,
        http_version: version,
        headers,
        body_length: content_length,
        must_send_continue: expects_continue,
        notify_when_responded: None,
    })
}

/// Reads the `Transfer-Encoding` and `Content-Length` headers of a request.
///
/// Returns whether the body is chunked, and its length if it has a `Content-Length`. Fails if the
/// headers don't determine where the body ends without ambiguity.
fn body_framing(
    version: &HTTPVersion,
    headers: &[Header],
) -> Result<(bool, Option<usize>), RequestCreationError> {
    let has_transfer_encoding = headers.iter().any(|h| h.field.equiv("Transfer-Encoding"));
    // Several `Transfer-Encoding` lines together form one list of codings.
    let chunked_is_last = headers
        .iter()
        .filter(|h| h.field.equiv("Transfer-Encoding"))
        .flat_map(|h| h.value.as_str().split(','))
        .map(str::trim)
        .rfind(|coding| !coding.is_empty())
        .map_or(false, |coding| coding.eq_ignore_ascii_case("chunked"));

    let mut content_lengths = headers
        .iter()
        .filter(|h| h.field.equiv("Content-Length"))
        .map(|h| h.value.as_str());
    let content_length = match content_lengths.next() {
        None => None,
        Some(first) => {
            // `Content-Length` is 1*DIGIT (RFC 9110 section 8.6). Repeating the same value is
            // allowed, but different values, a list or a value that is out of range make the
            // length of the body ambiguous.
            let length = if first.bytes().all(|b| b.is_ascii_digit()) {
                first.parse::<usize>().ok()
            } else {
                None
            };
            if length.is_none() || content_lengths.any(|other| other != first) {
                return Err(RequestCreationError::InvalidFraming);
            }
            length
        }
    };

    if has_transfer_encoding {
        // RFC 9112 section 6.1: the length of the body can only be determined if chunked is the
        // final coding. HTTP/1.0 has no transfer codings, so its framing is treated as faulty.
        // Section 6.3 allows rejecting a request that has both `Transfer-Encoding` and
        // `Content-Length`, which is safer than ignoring one of them.
        if !chunked_is_last || *version < (1, 1) || content_length.is_some() {
            return Err(RequestCreationError::InvalidFraming);
        }
    }

    Ok((has_transfer_encoding, content_length))
}

impl Request {
    /// Returns true if the request was made through HTTPS.
    #[inline]
    pub fn secure(&self) -> bool {
        self.secure
    }

    /// Returns the method requested by the client (eg. `GET`, `POST`, etc.).
    #[inline]
    pub fn method(&self) -> &Method {
        &self.method
    }

    /// Returns the resource requested by the client.
    #[inline]
    pub fn url(&self) -> &str {
        &self.path
    }

    /// Returns a list of all headers sent by the client.
    #[inline]
    pub fn headers(&self) -> &[Header] {
        &self.headers
    }

    /// Returns the HTTP version of the request.
    #[inline]
    pub fn http_version(&self) -> &HTTPVersion {
        &self.http_version
    }

    /// Returns the length of the body in bytes.
    ///
    /// Returns `None` if the length is unknown.
    #[inline]
    pub fn body_length(&self) -> Option<usize> {
        self.body_length
    }

    /// Returns the address of the client that sent this request.
    ///
    /// The address is always `Some` for TCP listeners, but always `None` for UNIX listeners
    /// (as the remote address of a UNIX client is almost always unnamed).
    ///
    /// Note that this is gathered from the socket. If you receive the request from a proxy,
    /// this function will return the address of the proxy and not the address of the actual
    /// user.
    #[inline]
    pub fn remote_addr(&self) -> Option<&SocketAddr> {
        self.remote_addr.as_ref()
    }

    /// Sends a response with a `Connection: upgrade` header, then turns the `Request` into a `Stream`.
    ///
    /// The main purpose of this function is to support websockets.
    /// If you detect that the request wants to use some kind of protocol upgrade, you can
    ///  call this function to obtain full control of the socket stream.
    ///
    /// If you call this on a non-websocket request, tiny-http will wait until this `Stream` object
    ///  is destroyed before continuing to read or write on the socket. Therefore you should always
    ///  destroy it as soon as possible.
    pub fn upgrade<R: Read>(
        mut self,
        protocol: &str,
        response: Response<R>,
    ) -> Box<dyn ReadWrite + Send> {
        use crate::util::CustomStream;

        response
            .raw_print(
                self.response_writer.as_mut().unwrap().by_ref(),
                self.http_version.clone(),
                &self.headers,
                false,
                Some(protocol),
            )
            .ok(); // TODO: unused result

        self.response_writer.as_mut().unwrap().flush().ok(); // TODO: unused result

        let stream = CustomStream::new(self.extract_reader_impl(), self.extract_writer_impl());
        if let Some(sender) = self.notify_when_responded.take() {
            let stream = NotifyOnDrop {
                sender,
                inner: stream,
            };
            Box::new(stream) as Box<dyn ReadWrite + Send>
        } else {
            Box::new(stream) as Box<dyn ReadWrite + Send>
        }
    }

    /// Allows to read the body of the request.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # extern crate rustc_serialize;
    /// # extern crate tiny_http;
    /// # use rustc_serialize::json::Json;
    /// # use std::io::Read;
    /// # fn get_content_type(_: &tiny_http::Request) -> &'static str { "" }
    /// # fn main() {
    /// # let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
    /// let mut request = server.recv().unwrap();
    ///
    /// if get_content_type(&request) == "application/json" {
    ///     let mut content = String::new();
    ///     request.as_reader().read_to_string(&mut content).unwrap();
    ///     let json: Json = content.parse().unwrap();
    /// }
    /// # }
    /// ```
    ///
    /// If the client sent a `Expect: 100-continue` header with the request, calling this
    ///  function will send back a `100 Continue` response.
    #[inline]
    pub fn as_reader(&mut self) -> &mut dyn Read {
        if self.must_send_continue {
            let msg = Response::new_empty(StatusCode(100));
            msg.raw_print(
                self.response_writer.as_mut().unwrap().by_ref(),
                self.http_version.clone(),
                &self.headers,
                true,
                None,
            )
            .ok();
            self.response_writer.as_mut().unwrap().flush().ok();
            self.must_send_continue = false;
        }

        self.data_reader.as_mut().unwrap()
    }

    /// Turns the `Request` into a writer.
    ///
    /// The writer has a raw access to the stream to the user.
    /// This function is useful for things like CGI.
    ///
    /// Note that the destruction of the `Writer` object may trigger
    /// some events. For exemple if a client has sent multiple requests and the requests
    /// have been processed in parallel, the destruction of a writer will trigger
    /// the writing of the next response.
    /// Therefore you should always destroy the `Writer` as soon as possible.
    #[inline]
    pub fn into_writer(mut self) -> Box<dyn Write + Send + 'static> {
        let writer = self.extract_writer_impl();
        if let Some(sender) = self.notify_when_responded.take() {
            let writer = NotifyOnDrop {
                sender,
                inner: writer,
            };
            Box::new(writer) as Box<dyn Write + Send + 'static>
        } else {
            writer
        }
    }

    /// Extract the response `Writer` object from the Request, dropping this `Writer` has the same side effects
    /// as the object returned by `into_writer` above.
    ///
    /// This may only be called once on a single request.
    fn extract_writer_impl(&mut self) -> Box<dyn Write + Send + 'static> {
        use std::mem;

        assert!(self.response_writer.is_some());

        let mut writer = None;
        mem::swap(&mut self.response_writer, &mut writer);
        writer.unwrap()
    }

    /// Extract the body `Reader` object from the Request.
    ///
    /// This may only be called once on a single request.
    fn extract_reader_impl(&mut self) -> Box<dyn Read + Send + 'static> {
        use std::mem;

        assert!(self.data_reader.is_some());

        let mut reader = None;
        mem::swap(&mut self.data_reader, &mut reader);
        reader.unwrap()
    }

    /// Sends a response to this request.
    #[inline]
    pub fn respond<R>(mut self, response: Response<R>) -> Result<(), IoError>
    where
        R: Read,
    {
        let res = self.respond_impl(response);
        if let Some(sender) = self.notify_when_responded.take() {
            sender.send(()).unwrap();
        }
        res
    }

    fn respond_impl<R>(&mut self, response: Response<R>) -> Result<(), IoError>
    where
        R: Read,
    {
        let mut writer = self.extract_writer_impl();

        let do_not_send_body = self.method == Method::Head;

        Self::ignore_client_closing_errors(response.raw_print(
            writer.by_ref(),
            self.http_version.clone(),
            &self.headers,
            do_not_send_body,
            None,
        ))?;

        Self::ignore_client_closing_errors(writer.flush())
    }

    fn ignore_client_closing_errors(result: io::Result<()>) -> io::Result<()> {
        result.or_else(|err| match err.kind() {
            ErrorKind::BrokenPipe => Ok(()),
            ErrorKind::ConnectionAborted => Ok(()),
            ErrorKind::ConnectionRefused => Ok(()),
            ErrorKind::ConnectionReset => Ok(()),
            _ => Err(err),
        })
    }

    pub(crate) fn with_notify_sender(mut self, sender: Sender<()>) -> Self {
        self.notify_when_responded = Some(sender);
        self
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
        write!(
            formatter,
            "Request({} {} from {:?})",
            self.method, self.path, self.remote_addr
        )
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        if self.response_writer.is_some() {
            let response = Response::empty(500);
            let _ = self.respond_impl(response); // ignoring any potential error
            if let Some(sender) = self.notify_when_responded.take() {
                let _ = sender.send(());
            }
        }
    }
}

/// Dummy trait that regroups the `Read` and `Write` traits.
///
/// Automatically implemented on all types that implement both `Read` and `Write`.
pub trait ReadWrite: Read + Write {}
impl<T> ReadWrite for T where T: Read + Write {}

#[cfg(test)]
mod tests {
    use super::{body_framing, Request, RequestCreationError};
    use crate::common::{HTTPVersion, Header};

    fn framing(version: (u8, u8), headers: &[&str]) -> Option<(bool, Option<usize>)> {
        let headers: Vec<Header> = headers.iter().map(|h| h.parse().unwrap()).collect();
        match body_framing(&HTTPVersion::from(version), &headers) {
            Ok(framing) => Some(framing),
            Err(RequestCreationError::InvalidFraming) => None,
            Err(e) => panic!("unexpected error: {:?}", e),
        }
    }

    // CVE-2026-66752: the value of Transfer-Encoding was ignored, so a request could be framed
    // differently by tiny-http and by a proxy in front of it.
    #[test]
    fn transfer_encoding_must_end_with_chunked() {
        assert_eq!(
            framing((1, 1), &["Transfer-Encoding: chunked"]),
            Some((true, None))
        );
        assert_eq!(
            framing((1, 1), &["Transfer-Encoding: Chunked"]),
            Some((true, None))
        );
        assert_eq!(
            framing((1, 1), &["Transfer-Encoding: gzip, chunked"]),
            Some((true, None))
        );
        assert_eq!(
            framing(
                (1, 1),
                &["Transfer-Encoding: gzip", "Transfer-Encoding: chunked"]
            ),
            Some((true, None))
        );

        assert_eq!(framing((1, 1), &["Transfer-Encoding: identity"]), None);
        assert_eq!(
            framing((1, 1), &["Transfer-Encoding: chunked, identity"]),
            None
        );
        assert_eq!(
            framing((1, 1), &["Transfer-Encoding: chunked;foo=bar"]),
            None
        );
        assert_eq!(
            framing(
                (1, 1),
                &["Transfer-Encoding: chunked", "Transfer-Encoding: gzip"]
            ),
            None
        );
        assert_eq!(
            framing((1, 1), &["Transfer-Encoding: chunked, ,"]),
            Some((true, None))
        );
        assert_eq!(framing((1, 1), &["Transfer-Encoding: ,"]), None);
        assert_eq!(framing((1, 1), &["Transfer-Encoding:"]), None);
    }

    #[test]
    fn transfer_encoding_rejected_with_content_length_or_http_1_0() {
        assert_eq!(
            framing((1, 1), &["Transfer-Encoding: chunked", "Content-Length: 5"]),
            None
        );
        assert_eq!(
            framing((1, 1), &["Content-Length: 5", "Transfer-Encoding: chunked"]),
            None
        );
        assert_eq!(framing((1, 0), &["Transfer-Encoding: chunked"]), None);
    }

    #[test]
    fn content_length_must_be_unambiguous() {
        assert_eq!(framing((1, 1), &[]), Some((false, None)));
        assert_eq!(
            framing((1, 1), &["Content-Length: 5"]),
            Some((false, Some(5)))
        );
        assert_eq!(
            framing((1, 0), &["Content-Length: 0"]),
            Some((false, Some(0)))
        );
        assert_eq!(
            framing((1, 1), &["Content-Length: 5", "Content-Length: 5"]),
            Some((false, Some(5)))
        );

        assert_eq!(
            framing((1, 1), &["Content-Length: 5", "Content-Length: 6"]),
            None
        );
        assert_eq!(framing((1, 1), &["Content-Length: 5, 5"]), None);
        assert_eq!(framing((1, 1), &["Content-Length: +5"]), None);
        assert_eq!(framing((1, 1), &["Content-Length: -1"]), None);
        assert_eq!(framing((1, 1), &["Content-Length: abc"]), None);
        assert_eq!(framing((1, 1), &["Content-Length: "]), None);
        assert_eq!(
            framing((1, 1), &["Content-Length: 99999999999999999999999"]),
            None
        );
    }

    #[test]
    fn must_be_send() {
        #![allow(dead_code)]
        fn f<T: Send>(_: &T) {}
        fn bar(rq: &Request) {
            f(rq);
        }
    }
}
