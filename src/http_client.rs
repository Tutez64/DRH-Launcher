use reqwest::blocking::{Client, ClientBuilder};
use std::time::Duration;

/// How long reaching a server may take, shared out equally between its
/// addresses: 2.5 seconds each for the four of GitHub's file server.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A client whose requests give up after `timeout`, and which moves on to a
/// server's next address when one does not answer. Without a connect timeout,
/// only the system ends an attempt (21 seconds on Windows, two minutes on
/// Linux), so a single silent address, when it comes first, uses up the whole
/// `timeout` while the others work, as they do in a browser.
pub(crate) fn client_builder(timeout: Duration) -> ClientBuilder {
    Client::builder()
        .timeout(timeout)
        .connect_timeout(CONNECT_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};

    #[test]
    fn moves_on_from_an_address_that_does_not_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let answering = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        });
        // A private address nothing is expected to use: attempts to reach it
        // get no answer.
        let silent = SocketAddr::from(([10, 255, 255, 1], answering.port()));

        let response = client_builder(Duration::from_secs(15))
            .no_proxy()
            .resolve_to_addrs("files.test", &[silent, answering])
            .build()
            .unwrap()
            .get(format!("http://files.test:{}/", answering.port()))
            .send()
            .unwrap();

        assert_eq!(response.text().unwrap(), "ok");
    }
}
