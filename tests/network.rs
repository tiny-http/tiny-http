extern crate tiny_http;

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::thread;
use std::time::Duration;

#[allow(dead_code)]
mod support;

#[test]
fn connection_close_header() {
    let mut client = support::new_client_to_hello_world_server();

    (write!(client, "GET / HTTP/1.1\r\nConnection: keep-alive\r\n\r\n")).unwrap();
    thread::sleep(Duration::from_millis(1000));

    (write!(client, "GET / HTTP/1.1\r\nConnection: close\r\n\r\n")).unwrap();

    // if the connection was not closed, this will err with timeout
    // client.set_keepalive(Some(1)).unwrap(); FIXME: reenable this
    let mut out = Vec::new();
    client.read_to_end(&mut out).unwrap();
}

#[test]
fn http_1_0_connection_close() {
    let mut client = support::new_client_to_hello_world_server();

    (write!(client, "GET / HTTP/1.0\r\nHost: localhost\r\n\r\n")).unwrap();

    // if the connection was not closed, this will err with timeout
    // client.set_keepalive(Some(1)).unwrap(); FIXME: reenable this
    let mut out = Vec::new();
    client.read_to_end(&mut out).unwrap();
}

#[test]
fn detect_connection_closed() {
    let mut client = support::new_client_to_hello_world_server();

    (write!(client, "GET / HTTP/1.1\r\nConnection: keep-alive\r\n\r\n")).unwrap();
    thread::sleep(Duration::from_millis(1000));

    client.shutdown(Shutdown::Write).unwrap();

    // if the connection was not closed, this will err with timeout
    // client.set_keepalive(Some(1)).unwrap(); FIXME: reenable this
    let mut out = Vec::new();
    client.read_to_end(&mut out).unwrap();
}

#[test]
fn poor_network_test() {
    let mut client = support::new_client_to_hello_world_server();

    (write!(client, "G")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "ET /he")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "llo HT")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "TP/1.")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "1\r\nHo")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "st: localho")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "st\r\nConnec")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "tion: close\r")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (write!(client, "\n\r")).unwrap();
    thread::sleep(Duration::from_millis(100));
    (writeln!(client)).unwrap();

    // client.set_keepalive(Some(2)).unwrap(); FIXME: reenable this
    let mut data = String::new();
    client.read_to_string(&mut data).unwrap();
    assert!(data.ends_with("hello world"));
}

#[test]
fn pipelining_test() {
    let mut client = support::new_client_to_hello_world_server();

    (write!(client, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")).unwrap();
    (write!(client, "GET /hello HTTP/1.1\r\nHost: localhost\r\n\r\n")).unwrap();
    (write!(
        client,
        "GET /world HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    ))
    .unwrap();

    // client.set_keepalive(Some(2)).unwrap(); FIXME: reenable this
    let mut data = String::new();
    client.read_to_string(&mut data).unwrap();
    assert_eq!(data.split("hello world").count(), 4);
}

#[test]
fn server_crash_results_in_response() {
    let server = tiny_http::Server::http("0.0.0.0:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();

    thread::spawn(move || {
        server.recv().unwrap();
        // oops, server crash
    });

    (write!(
        client,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    ))
    .unwrap();

    // client.set_keepalive(Some(2)).unwrap(); FIXME: reenable this
    let mut content = String::new();
    client.read_to_string(&mut content).unwrap();
    assert!(&content[9..].starts_with('5')); // 5xx status code
}

#[test]
fn responses_reordered() {
    let (server, mut client) = support::new_one_server_one_client();

    (write!(client, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")).unwrap();
    (write!(
        client,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    ))
    .unwrap();

    thread::spawn(move || {
        let rq1 = server.recv().unwrap();
        let rq2 = server.recv().unwrap();

        thread::spawn(move || {
            rq2.respond(tiny_http::Response::from_string(
                "second request".to_owned(),
            ))
            .unwrap();
        });

        thread::sleep(Duration::from_millis(100));

        thread::spawn(move || {
            rq1.respond(tiny_http::Response::from_string("first request".to_owned()))
                .unwrap();
        });
    });

    // client.set_keepalive(Some(2)).unwrap(); FIXME: reenable this
    let mut content = String::new();
    client.read_to_string(&mut content).unwrap();
    assert!(content.ends_with("second request"));
}

#[test]
fn no_transfer_encoding_on_204() {
    let (server, mut client) = support::new_one_server_one_client();

    (write!(
        client,
        "GET / HTTP/1.1\r\nHost: localhost\r\nTE: chunked\r\nConnection: close\r\n\r\n"
    ))
    .unwrap();

    thread::spawn(move || {
        let rq = server.recv().unwrap();

        let resp = tiny_http::Response::empty(tiny_http::StatusCode(204));
        rq.respond(resp).unwrap();
    });

    let mut content = String::new();
    client.read_to_string(&mut content).unwrap();

    assert!(content.starts_with("HTTP/1.1 204"));
    assert!(!content.contains("Transfer-Encoding: chunked"));
}

/* FIXME: uncomment and fix
#[test]
fn connection_timeout() {
    let (server, mut client) = {
        let server = tiny_http::ServerBuilder::new()
            .with_client_connections_timeout(3000)
            .with_random_port().build().unwrap();
        let port = server.server_addr().port();
        let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        (server, client)
    };

    let (tx_stop, rx_stop) = mpsc::channel();

    // executing server in parallel
    thread::spawn(move || {
        loop {
            server.try_recv();
            thread::sleep(Duration::from_millis(100));
            if rx_stop.try_recv().is_ok() { break }
        }
    });

    // waiting for the 408 response
    let mut content = String::new();
    client.read_to_string(&mut content).unwrap();
    assert!(&content[9..].starts_with("408"));

    // stopping server
    tx_stop.send(());
}
*/

#[test]
fn chunked_threshold() {
    let resp = tiny_http::Response::from_string("test".to_string());
    assert_eq!(resp.chunked_threshold(), 32768);
    assert_eq!(resp.with_chunked_threshold(42).chunked_threshold(), 42);
}

#[test]
fn unread_body_with_huge_content_length_does_not_allocate_it() {
    // The declared Content-Length is attacker-controlled. Dropping a request whose body was
    // never read must not allocate a buffer of that size.
    let (server, mut client) = support::new_one_server_one_client();

    write!(
        client,
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        isize::MAX
    )
    .unwrap();
    // No body follows. Closing the write half lets the server's drain reach end of stream.
    client.shutdown(Shutdown::Write).unwrap();

    let request = server.recv().unwrap();
    // Respond without touching the body, as a server rejecting the request would.
    request
        .respond(tiny_http::Response::from_string("rejected").with_status_code(413))
        .unwrap();

    let mut content = String::new();
    client.read_to_string(&mut content).unwrap();
    assert!(content.starts_with("HTTP/1.1 413"));
}

#[test]
fn bare_cr_or_lf_in_request_is_rejected() {
    // CVE-2026-66753: a bare CR or LF inside a header value used to reach the application.
    let requests = [
        "GET / HTTP/1.1\r\nHost: localhost\r\nX-Test: aaa\nbbb\r\n\r\n",
        "GET / HTTP/1.1\r\nHost: localhost\r\nX-Test: aaa\rbbb\r\n\r\n",
        "GET / HTTP/1.1\r\nHost: localhost\r\nX-Test: aaa\n\r\n\r\n",
        "GET /a\nb HTTP/1.1\r\nHost: localhost\r\n\r\n",
    ];

    for request in requests {
        let (server, mut client) = support::new_one_server_one_client();
        client.write_all(request.as_bytes()).unwrap();

        let mut content = String::new();
        client.read_to_string(&mut content).unwrap();
        assert!(
            content.starts_with("HTTP/1.1 400"),
            "{:?} got {:?}",
            request,
            content
        );
        assert!(server.try_recv().unwrap().is_none(), "{:?}", request);
    }
}

#[test]
fn ambiguous_body_framing_is_rejected() {
    // CVE-2026-66752: tiny-http decoded any request with a Transfer-Encoding header as chunked,
    // while a proxy in front of it could use the Content-Length instead.
    let requests = [
        "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: identity\r\nContent-Length: 5\r\n\r\nhello",
        "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked, identity\r\n\r\n0\r\n\r\n",
        "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n",
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello!",
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: abc\r\n\r\n",
        "POST / HTTP/1.0\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    ];

    for request in requests {
        let (server, mut client) = support::new_one_server_one_client();
        client.write_all(request.as_bytes()).unwrap();

        let mut content = String::new();
        client.read_to_string(&mut content).unwrap();
        assert_eq!(
            content.split(' ').nth(1),
            Some("400"),
            "{:?} got {:?}",
            request,
            content
        );
        assert!(server.try_recv().unwrap().is_none(), "{:?}", request);
    }
}

#[test]
fn unread_part_of_chunked_body_is_not_parsed_as_a_request() {
    // The part of a chunked body that the application doesn't read used to be parsed as the next
    // request. A proxy in front sees a single request, so a client could hide a second one in the
    // body and get it past the proxy's rules.
    for limit in [0, 1024] {
        let (server, mut client) = support::new_one_server_one_client();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();

        let body = "A".repeat(1024) + "GET /smuggled HTTP/1.1\r\nHost: localhost\r\n\r\n";
        write!(
            client,
            "POST /upload HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            body.len(),
            body
        )
        .unwrap();

        let mut request = server
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .expect("no request");
        assert_eq!(request.url(), "/upload");
        // an application that accepts at most `limit` bytes of body
        let mut start = Vec::new();
        request
            .as_reader()
            .take(limit)
            .read_to_end(&mut start)
            .unwrap();
        request.respond(tiny_http::Response::empty(204)).unwrap();

        // the rest of the body is skipped, and the connection stays usable
        write!(
            client,
            "GET /next HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let request = server
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .expect("no second request");
        assert_eq!(request.url(), "/next", "limit {}", limit);
        request.respond(tiny_http::Response::empty(204)).unwrap();

        let mut content = String::new();
        client.read_to_string(&mut content).unwrap();
        assert_eq!(content.matches("HTTP/1.1 204").count(), 2, "{:?}", content);
    }
}

#[test]
fn connection_is_closed_when_chunked_body_fails_to_decode() {
    // tiny-http doesn't read trailer fields (#18): the decoder fails on the first byte of one.
    // The connection then continued from the second byte, so the rest of the line reached the
    // application as a request, whether or not it had read the body.
    for read_body in [true, false] {
        let (server, mut client) = support::new_one_server_one_client();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();

        write!(
            client,
            "POST /upload HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nTrailer: A\r\n\r\n\
             5\r\nhello\r\n0\r\nA: /smuggled HTTP/1.1\r\n\r\n"
        )
        .unwrap();

        let mut request = server
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .expect("no request");
        assert_eq!(request.url(), "/upload");
        if read_body {
            let mut body = Vec::new();
            assert!(request.as_reader().read_to_end(&mut body).is_err());
        }
        request.respond(tiny_http::Response::empty(204)).unwrap();

        // the server closes the connection after the response
        let mut content = String::new();
        client.read_to_string(&mut content).unwrap();
        assert!(content.starts_with("HTTP/1.1 204"), "{:?}", content);
        assert!(
            server.try_recv().unwrap().is_none(),
            "read_body {}",
            read_body
        );
    }
}

#[test]
fn long_unread_chunked_body_is_not_parsed_as_a_request() {
    // Only so much of an unread body is skipped. Past that, the connection is closed: parsing
    // would otherwise resume in the middle of the body.
    let (server, client) = support::new_one_server_one_client();

    write!(
        &client,
        "POST /upload HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n"
    )
    .unwrap();
    // the body is written from another thread: the server stops reading it at some point
    let mut writer = client.try_clone().unwrap();
    thread::spawn(move || {
        let request = "GET /smuggled HTTP/1.1\r\nHost: localhost\r\n\r\n";
        for filler in [64 * 1024, 256 * 1024, 1024 * 1024] {
            let body = "A".repeat(filler) + request;
            let _ = write!(writer, "{:x}\r\n{}\r\n", body.len(), body);
        }
        let _ = write!(writer, "0\r\n\r\n");
    });

    let request = server
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .expect("no request");
    assert_eq!(request.url(), "/upload");
    request.respond(tiny_http::Response::empty(204)).unwrap();

    assert!(server
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .is_none());
}

#[test]
fn unread_chunked_body_after_expect_continue_closes_connection() {
    // A client that sent `Expect: 100-continue` doesn't send the body until it gets the
    // `100 Continue`. If the application answers without reading the body, the connection is
    // closed instead of waiting for a body that may never come.
    let (server, mut client) = support::new_one_server_one_client();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();

    write!(
        client,
        "POST /upload HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nExpect: 100-continue\r\n\r\n"
    )
    .unwrap();

    let request = server
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .expect("no request");
    request.respond(tiny_http::Response::empty(413)).unwrap();

    let mut content = String::new();
    client.read_to_string(&mut content).unwrap();
    assert!(content.starts_with("HTTP/1.1 413"), "{:?}", content);
}
