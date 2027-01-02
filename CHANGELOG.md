# Changes

## 0.12.4

This release fixes a way a single request could crash the thread answering it, and replaces an unmaintained dependency
of the `ssl-rustls` feature. Upgrading is recommended for all users.

* [Ignore a `NaN` weight in the `TE` header](https://github.com/tiny-http/tiny-http/pull/305)

  A `TE` header with a `q=NaN` weight and more than 20 encodings made `Request::respond` panic on Rust 1.81 and later,
  so one request could bring down the thread answering it
  ([#303](https://github.com/tiny-http/tiny-http/issues/303), reported by @meng-xu-cs). A `NaN` weight is now ignored.
  Thanks @EZA2405!

* [Replace the unmaintained `rustls-pemfile` with `rustls-pki-types`](https://github.com/tiny-http/tiny-http/pull/306)

  `rustls-pemfile` is unmaintained ([RUSTSEC-2025-0134](https://rustsec.org/advisories/RUSTSEC-2025-0134)). With
  `ssl-rustls`, certificates and keys are now parsed by `rustls-pki-types` 1.10.1 or later. `Server::https` no longer
  panics when the key file has no PKCS#8 or PKCS#1 key: it returns an error, and SEC1 (`EC PRIVATE KEY`) keys are now
  accepted. The error for a malformed PEM file has a different type and message. The `rustls-pemfile` feature remains
  but does nothing. Thanks @loorr!

* Test and example fixes: longer timeouts in the promptness tests
  ([#311](https://github.com/tiny-http/tiny-http/pull/311)), the huge `Content-Length` test on 32-bit targets
  ([#304](https://github.com/tiny-http/tiny-http/pull/304)), and no more deprecated `rustc-serialize` or old `sha1` in
  the websockets example ([#307](https://github.com/tiny-http/tiny-http/pull/307),
  [#308](https://github.com/tiny-http/tiny-http/pull/308)). Thanks @LambdaBytes!

## 0.12.3

This release fixes a security vulnerability reported by Tjep Meindersma (Multivis.AI B.V.). All earlier versions are
affected, including 0.12.2. Upgrading is strongly recommended.

* [Don't parse an unread chunked body as the next request](https://github.com/tiny-http/tiny-http/pull/312)

  When an application didn't read a chunked request body to its end, the rest of the body was parsed as the next
  request on the connection. A proxy in front sees a single request, so a client could hide a second one in the body
  and get it past the proxy's rules. A trailer section after the last chunk did the same even when the whole body was
  read. Now an error while decoding a chunked body closes the connection after the response. When a request is
  dropped, up to 256 KiB of its unread chunked body is read and discarded so that the connection can be reused, and a
  longer body closes the connection. A chunked body that was never read after `Expect: 100-continue` also closes the
  connection.

## 0.12.2

This release fixes two security vulnerabilities, both reported by theopaid. All earlier versions are affected, including
0.12.1. Upgrading is strongly recommended.

* [Reject CR and LF in header names and values](https://github.com/tiny-http/tiny-http/pull/299)
  ([CVE-2026-66753](https://github.com/tiny-http/tiny-http/issues/288))

  `Header::from_bytes` accepted CR and LF in header values and names, and responses wrote them unchanged, so an
  application that put request data into a response header let a client inject headers or split the response.
  `Header::from_bytes` and `Header::from_str` now reject names that aren't valid header names and values that contain
  a control character other than horizontal tab. Responses also check their headers before sending: a response with an
  invalid header is replaced by an empty `500 Internal Server Error`, and `Request::respond` returns an `InvalidInput`
  error. A bare CR or LF in a request line or header line now gets a `400 Bad Request`.

* [Reject requests with ambiguous body framing](https://github.com/tiny-http/tiny-http/pull/300)
  ([CVE-2026-66752](https://github.com/tiny-http/tiny-http/issues/287))

  Any request with a `Transfer-Encoding` header was decoded as chunked, whatever its value, and its `Content-Length`
  ignored. Behind a proxy that used the `Content-Length` instead, a client could smuggle a second request past the
  proxy. These requests now get a `400 Bad Request` and the connection is closed: a `Transfer-Encoding` whose final
  coding isn't `chunked`, `Transfer-Encoding` together with `Content-Length`, `Transfer-Encoding` in an HTTP/1.0
  request, an invalid `Content-Length`, and several `Content-Length` headers with different values.

## 0.12.1

This release fixes several ways a single client could crash the server or stop it from accepting connections. Upgrading
is recommended for all users.

* [Don't allocate the declared `Content-Length` when dropping an unread request body](https://github.com/tiny-http/tiny-http/pull/294)

  Dropping a request whose body hadn't been read allocated a buffer as large as the client's declared `Content-Length`,
  so one request with a huge `Content-Length` could abort the process. The remaining body is now drained through a
  fixed-size buffer. Thanks @dayton-capra!

* [Run the TLS handshake outside the accept thread](https://github.com/tiny-http/tiny-http/pull/297)

  A client that opened a connection and never sent its TLS handshake stopped an HTTPS server from accepting any other
  connection. The handshake now runs in the task that serves the connection, with a 30 second timeout. Thanks
  @benoit-nexthop!

* [Update `rustls` to 0.23](https://github.com/tiny-http/tiny-http/pull/271)

  Fixes [RUSTSEC-2024-0336](https://rustsec.org/advisories/RUSTSEC-2024-0336) for users of `ssl-rustls`. tiny-http keeps
  using the `ring` crypto backend. `ssl-rustls` now requires Rust 1.71 or newer. Thanks @jayvdb!

* [Fix queued connections never being served during bursts of persistent connections](https://github.com/tiny-http/tiny-http/pull/291)

  The task pool could count an idle worker twice, leaving connections queued until another connection closed. Thanks
  @bokuweb!

* [Keep accepting connections after `ECONNABORTED`](https://github.com/tiny-http/tiny-http/pull/284)

  An `ECONNABORTED` error from `accept()` used to stop the server from accepting new connections. Thanks @asomers!

* [Don't panic when the client has already disconnected](https://github.com/tiny-http/tiny-http/pull/285) (thanks
  @nickwood) and [don't panic in `Drop` implementations](https://github.com/tiny-http/tiny-http/pull/275) (thanks
  @CosmicHorrorDev).

* [Add the `ssl-native-tls` feature](https://github.com/tiny-http/tiny-http/pull/241) to use
  [`native-tls`](https://crates.io/crates/native-tls) as the TLS backend. Thanks @zvolin!

* [Make the `log` dependency optional](https://github.com/tiny-http/tiny-http/pull/230)

  Logging is now behind the `log` feature, which is enabled by default. If you build with `default-features = false`,
  add `features = ["log"]` to keep logging. Thanks @chloekek!

* [`Response` is now `#[must_use]`](https://github.com/tiny-http/tiny-http/pull/259), so building a response and
  forgetting to send it produces a compiler warning. Thanks @JarredAllen!

* The minimum supported Rust version is now 1.60, and CI is working again
  ([#274](https://github.com/tiny-http/tiny-http/pull/274), thanks @CosmicHorrorDev).

## 0.12.0
* Bumped the minimum compiler version tested by CI to 1.56 - this is necessary due to an increasing number of dependencies
  introducing Cargo manifest features only supported on newer versions of Rust.

* [Add support for UNIX sockets](https://github.com/tiny-http/tiny-http/pull/224)

  Thanks to @ColonelThirtyTwo for adding support for binding to UNIX sockets when creating a tiny-http server. This change
  makes a few small breaking API modifications, if you are constructing `ServerConfig` manually you will need to use the new `ListenAddr`
  type rather than directly supplying a `net::SocketAddr`. Likewise `Server::server_addr()` will now return an enum that can
  represent either a TCP socket or a UNIX socket.

  Finally `Request::remote_addr()` now returns an `Option<&SocketAddr>` as UNIX sockets don't ever have a remote host.

* [Reduce required dependencies by switching to `httpdate`](https://github.com/tiny-http/tiny-http/pull/228)

  @esheppa replaced our internal HTTPDate type with the `httpdate` library (used extensively in the community by Hyper, Tokio and others)
  which reduces our baseline dependency tree from 18 crates to 5!

* `TestRequest::path` no longer has a `'static` bound, allowing for fuzzers to generate test request paths at runtime.

* Unpinned `zeroize` so it can float around any stable `^1` version.

## 0.11.0

* [Add support for Rustls](https://github.com/tiny-http/tiny-http/pull/218)

  Thanks to @3xmblzj5 and @travispaul for their help in implementing [`Rustls`](https://github.com/rustls/rustls) as a
  drop-in replacement for OpenSSL, you can now build `tiny-http` with TLS support without any external dependencies!
  OpenSSL will remain the default implementation if you just enable the `ssl` feature, but you are strongly encouraged
  to use `ssl-rustls` where possible!

* [Fix incorrect certificate chain loading](https://github.com/tiny-http/tiny-http/commit/876efd6b752e991c699d27d3d0ad9a47e9d35c29)

  Fix a longstanding bug where we were only loading the first (i.e. the leaf) certificate from any PEM file supplied by
  the user.


## 0.10.0

* [Replace chrono with time-rs](https://github.com/tiny-http/tiny-http/commit/75ac7758fd0ca660c35f58c2a36edb23a42cda32)

  `chrono` was only used to store and format `DateTime` into the slightly odd format required by RFC 7231, so to
  avoid the numerous RUSTSEC advisories generated by the `localtime_r` issue, we can just drop it entirely and switch
  to `time-rs`.
  Unfortunately this means we need to **bump our minimum tested compiler version to 1.51**, and as such this change
  requires a full minor release.

## 0.9.0

* [Rust 2018 Refactor](https://github.com/tiny-http/tiny-http/pull/208)
* [Enable prompt responses, before the request has been fully read](https://github.com/tiny-http/tiny-http/pull/207)

  This isn't an API change, but does result in different behaviour to 0.8.2 and so justifies a minor version bump.

  HTTP requests now return a boxed `FusedReader` which drops the underlying
  reader once it reaches EOF, such that the reader no longer needs to be
  explicitly consumed and the server may now respond with e.g. a "413 Payload
  too large" without waiting for the whole reader.

* Bumped the minimum compiler version tested by CI to 1.48 (the version supported in Debian Bullseye)

## 0.8.2

* [Add TestRequest for writing server tests more easily](https://github.com/tiny-http/tiny-http/pull/203)

## 0.8.1

* [Don't set Transfer-Encoding for 1xx or 204 Responses](https://github.com/tiny-http/tiny-http/pull/198)

## 0.8.0

* [Fix RUSTSEC-2020-0031](https://github.com/tiny-http/tiny-http/pull/190)
* [Filter out the same socket-closing errors on flush as on write](https://github.com/tiny-http/tiny-http/pull/192)
* [response: Drop the use of EqualReader for TransferEncoding::Identity](https://github.com/tiny-http/tiny-http/pull/183)
* [Add unblock method for graceful shutdown](https://github.com/tiny-http/tiny-http/pull/184)
* [Response: Don't forget `chunked_threshold`](https://github.com/tiny-http/tiny-http/pull/177)
* [Response: Allow manual handling of Range requests](https://github.com/tiny-http/tiny-http/pull/175)
* [Feature | Getters for Response Status Code & Data Length Properties](https://github.com/tiny-http/tiny-http/pull/186)

## 0.7.0

* [Fix HTTPS deadlock](https://github.com/tiny-http/tiny-http/pull/151)
* [Relicense to MIT/Apache-2.0](https://github.com/tiny-http/tiny-http/pull/163)
* [Update `ascii` dependency](https://github.com/tiny-http/tiny-http/pull/165)
* [Fix typo in README](https://github.com/tiny-http/tiny-http/pull/171)
* [Fix compilation errors in benchmark](https://github.com/tiny-http/tiny-http/pull/170)
* [Update `url` dependency](https://github.com/tiny-http/tiny-http/pull/168)
* [Update `chunked_transfer` dependency](https://github.com/tiny-http/tiny-http/pull/166)

## 0.6.2

* [Remove AsciiExt usage](https://github.com/tiny-http/tiny-http/pull/152)
* [Remove unused EncodingDecoder](https://github.com/tiny-http/tiny-http/pull/153)

## 0.6.1

* [Fix documentation typo](https://github.com/tiny-http/tiny-http/pull/148)
* [Expose chunked_threshold on Response](https://github.com/tiny-http/tiny-http/pull/150)

## 0.6.0

* [Bump dependencies](https://github.com/tiny-http/tiny-http/pull/142)
* [Fix `next_header_source` alignment](https://github.com/tiny-http/tiny-http/pull/140)

## 0.5.9

* Expanded and changed status code description mapping according to IANA registry:
 * https://github.com/tiny-http/tiny-http/pull/138

## 0.5.8

* Update links to reflect repository ownership change: https://github.com/frewsxcv/tiny-http -> https://github.com/tiny-http/tiny-http

## 0.5.7

* Fix using Transfer-Encoding: identity with no content length
 * https://github.com/tiny-http/tiny-http/pull/126

## 0.5.6

* Update link to documentation
 * https://github.com/tiny-http/tiny-http/pull/123
* Fix websockets
 * https://github.com/tiny-http/tiny-http/pull/124
* Drop the request reader earlier
 * https://github.com/tiny-http/tiny-http/pull/125

## 0.5.5

* Start using the log crate
 * https://github.com/tiny-http/tiny-http/pull/121
* Unblock the accept thread on shutdown
 * https://github.com/tiny-http/tiny-http/pull/120

## 0.5.4

* Fix compilation warnings
 * https://github.com/tiny-http/tiny-http/pull/118

## 0.5.3

* Add try_recv_timeout function to the server
 * https://github.com/tiny-http/tiny-http/pull/116

## 0.5.2

* Update ascii to version 0.7
 * https://github.com/tiny-http/tiny-http/pull/114

## 0.5.1

* Request::respond now returns an IoResult
 * https://github.com/tiny-http/tiny-http/pull/110

## 0.5.0

* HTTPS support
 * https://github.com/tiny-http/tiny-http/pull/107
* Rework the server creation API
 * https://github.com/tiny-http/tiny-http/pull/106

## 0.4.1

* Allow binding to a nic by specifying the socket address
 * https://github.com/tiny-http/tiny-http/pull/103

## 0.4.0

* Make Method into an enum instead of a character string
 * https://github.com/tiny-http/tiny-http/pull/102
