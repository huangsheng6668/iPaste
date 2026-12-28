//! 仅供测试的本地 HTTP/1.1 端点。每个连接读取一个 GET 或 JSON 请求。
//! 用 Content-Length 标记响应结束，保留连接到测试结束。Windows 回环上使用
//! Connection: close 时，即使服务端等到对端 EOF，客户端仍可能收到 IncompleteMessage。
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

pub struct HttpMock {
    pub url: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}

impl HttpMock {
    pub fn new(status: u16, headers: &str, body: impl AsRef<[u8]>) -> Self {
        let body = body.as_ref();
        let mut reply = format!(
            "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\n{headers}\r\n",
            body.len()
        )
        .into_bytes();
        reply.extend_from_slice(body);
        Self::start(Some(reply))
    }

    /// None 表示只接收请求，用于超时和后台响应性测试。
    pub fn start(response: Option<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let (stop, shutdown) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut connections = Vec::new();
            loop {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        if shutdown.recv_timeout(Duration::from_millis(2)).is_ok() {
                            break;
                        }
                        continue;
                    }
                    Err(err) => panic!("accept mock request: {err}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let request = read_request(&mut stream);
                captured.lock().unwrap().push(request);
                if let Some(reply) = &response {
                    stream.write_all(reply).unwrap();
                }
                connections.push(stream);
            }
        });
        Self {
            url,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for HttpMock {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.expect("HTTP mock worker failed");
            }
        }
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    let mut total = None;
    loop {
        let n = stream.read(&mut buf).expect("read mock request");
        assert_ne!(n, 0, "incomplete HTTP request");
        bytes.extend_from_slice(&buf[..n]);
        if total.is_none() {
            if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = std::str::from_utf8(&bytes[..pos]).unwrap();
                let length = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.trim().parse::<usize>().unwrap());
                let length = match length {
                    Some(length) => length,
                    None if headers.starts_with("GET ") => 0,
                    None => panic!("expected JSON request with Content-Length"),
                };
                total = Some(pos + 4 + length);
            }
        }
        if total.is_some_and(|end| bytes.len() >= end) {
            return String::from_utf8(bytes).unwrap();
        }
    }
}
