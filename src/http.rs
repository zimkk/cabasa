//! A small HTTP/1.1 client: POST and GET, kept-alive connections, chunked bodies, server-sent events
//! and `CONNECT` proxies.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Where a request goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Url {
    /// Takes `http://` and `https://`.
    pub fn parse(text: &str) -> Result<Url, HttpError> {
        let (is_https, rest) = if let Some(rest) = text.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = text.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err(HttpError::Url(format!("`{}` doesn't start with http:// or https://", text)));
        };
        for byte in rest.bytes() {
            if byte <= b' ' || byte == 127 {
                return Err(HttpError::Url("a URL can't hold spaces or control characters".to_string()));
            }
        }
        let end = rest.find('/').unwrap_or(rest.len());
        let (place, path) = (&rest[..end], &rest[end..]);
        if place.contains('@') || place.contains('?') || place.contains('#') {
            return Err(HttpError::Url("a URL can't hold a user name, or a query before its path".to_string()));
        }
        let (host, port) = if let Some(rest) = place.strip_prefix('[') {
            let end = rest.find(']').ok_or(HttpError::Url("an IPv6 address has no `]`".to_string()))?;
            (&rest[..end], rest[end + 1..].strip_prefix(':'))
        } else {
            match place.rfind(':') {
                Some(at) => (&place[..at], Some(&place[at + 1..])),
                None => (place, None),
            }
        };
        if host.is_empty() {
            return Err(HttpError::Url("a URL needs a host".to_string()));
        }
        let port = match port {
            Some(text) => text.parse::<u16>().map_err(|_| HttpError::Url(format!("bad port `{}`", text)))?,
            None => {
                if is_https {
                    443
                } else {
                    80
                }
            }
        };
        let path = if path.is_empty() { "/".to_string() } else { path.to_string() };
        Ok(Url { is_https: is_https, host: host.to_string(), port: port, path: path })
    }

    fn authority(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let usual = if self.is_https { 443 } else { 80 };
        if self.port == usual { host } else { format!("{}:{}", host, self.port) }
    }
}

/// Why a request failed.
#[derive(Debug)]
pub enum HttpError {
    /// The address makes no sense.
    Url(String),
    /// No connection came about, so the server got nothing.
    Connect(String),
    /// The other side couldn't prove who it is, or OpenSSL failed. The server got nothing.
    Tls(String),
    /// The connection broke. The server may have done the request.
    Io(String),
    /// The server's answer isn't HTTP that this client understands, or is over a limit.
    Protocol(String),
    /// The caller wanted no more of the answer.
    Stopped,
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Url(why) => write!(f, "bad URL: {}", why),
            HttpError::Connect(why) => write!(f, "can't connect: {}", why),
            HttpError::Tls(why) => write!(f, "TLS failed: {}", why),
            HttpError::Io(why) => write!(f, "the connection broke: {}", why),
            HttpError::Protocol(why) => write!(f, "bad HTTP answer: {}", why),
            HttpError::Stopped => write!(f, "stopped"),
        }
    }
}

fn broken(error: io::Error) -> HttpError {
    HttpError::Io(error.to_string())
}

/// Bytes both ways, over TCP or TLS.
pub trait Stream: Send {
    /// Reads some bytes, and gives 0 at the end.
    fn receive(&mut self, buffer: &mut [u8]) -> io::Result<usize>;
    /// Writes all of the bytes.
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Whether the other side still listens, as far as we can tell without waiting.
    fn is_open(&mut self) -> bool;
}

/// Looks at a socket without waiting. `None` means that nothing has come.
pub fn glance(socket: &TcpStream) -> Option<usize> {
    let mut byte = [0u8; 1];
    if socket.set_nonblocking(true).is_err() {
        return Some(0);
    }
    let seen = socket.peek(&mut byte);
    if socket.set_nonblocking(false).is_err() {
        return Some(0);
    }
    match seen {
        Ok(count) => Some(count),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => None,
        Err(_) => Some(0),
    }
}

struct Plain(TcpStream);

impl Stream for Plain {
    fn receive(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)
    }

    fn is_open(&mut self) -> bool {
        glance(&self.0).is_none()
    }
}

/// A connection with the bytes that were read ahead.
struct Connection {
    stream: Box<dyn Stream>,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
}

const BUFFER: usize = 16 * 1024;
const MAX_HEAD: usize = 64 * 1024;

impl Connection {
    fn new(stream: Box<dyn Stream>) -> Connection {
        Connection { stream: stream, buffer: vec![0; BUFFER], start: 0, end: 0 }
    }

    /// Reads more once all is used. Gives `false` at the end of the stream.
    fn fill(&mut self) -> Result<bool, HttpError> {
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
            loop {
                match self.stream.receive(&mut self.buffer) {
                    Ok(count) => {
                        self.end = count;
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(broken(error)),
                }
            }
        }
        Ok(self.end > self.start)
    }

    /// Reads a line without its end. `budget` bounds what a server can make us keep.
    fn line(&mut self, budget: &mut usize) -> Result<String, HttpError> {
        let mut line: Vec<u8> = Vec::new();
        loop {
            if !self.fill()? {
                return Err(HttpError::Io("closed in the middle of an answer".to_string()));
            }
            let ready = &self.buffer[self.start..self.end];
            let (used, is_whole) = match ready.iter().position(|&byte| byte == b'\n') {
                Some(at) => (at + 1, true),
                None => (ready.len(), false),
            };
            if used > *budget {
                return Err(HttpError::Protocol("the head is too long".to_string()));
            }
            *budget -= used;
            line.extend_from_slice(&ready[..used]);
            self.start += used;
            if is_whole {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return String::from_utf8(line).map_err(|_| HttpError::Protocol("a head isn't UTF-8".to_string()));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Framing {
    /// So many bytes are left.
    Length(u64),
    /// So many are left of this chunk. At 0 comes the next one's size.
    Chunk(u64),
    UntilClose,
    Done,
}

/// An answer whose body is still on its way.
pub struct Response<'a> {
    pub status: u16,
    headers: Vec<(String, String)>,
    connection: Option<Connection>,
    framing: Framing,
    is_reusable: bool,
    is_first_chunk: bool,
    client: &'a Client,
    key: String,
}

impl<'a> Response<'a> {
    /// A header by its name in lower case.
    pub fn header(&self, name: &str) -> Option<&str> {
        for (key, value) in self.headers.iter() {
            if key.as_str() == name {
                return Some(value.as_str());
            }
        }
        None
    }

    /// The next bytes of the body, or an empty list at its end.
    pub fn chunk(&mut self) -> Result<Vec<u8>, HttpError> {
        if self.framing == Framing::Chunk(0) {
            self.next_chunk()?;
        }
        if self.framing == Framing::Length(0) {
            self.framing = Framing::Done;
        }
        if self.framing == Framing::Done {
            self.keep();
            return Ok(Vec::new());
        }
        let connection = match &mut self.connection {
            Some(connection) => connection,
            None => return Ok(Vec::new()),
        };
        if !connection.fill()? {
            if self.framing == Framing::UntilClose {
                self.framing = Framing::Done;
                self.connection = None;
                return Ok(Vec::new());
            }
            return Err(HttpError::Io("closed in the middle of an answer".to_string()));
        }
        let ready = connection.end - connection.start;
        let count = match self.framing {
            Framing::Length(left) | Framing::Chunk(left) if left < ready as u64 => left as usize,
            _ => ready,
        };
        let bytes = connection.buffer[connection.start..connection.start + count].to_vec();
        connection.start += count;
        match self.framing {
            Framing::Length(left) => self.framing = Framing::Length(left - count as u64),
            Framing::Chunk(left) => {
                self.framing = Framing::Chunk(left - count as u64);
            }
            _ => {}
        }
        Ok(bytes)
    }

    fn next_chunk(&mut self) -> Result<(), HttpError> {
        let connection = match &mut self.connection {
            Some(connection) => connection,
            None => return Ok(()),
        };
        let mut budget = MAX_HEAD;
        if !self.is_first_chunk && !connection.line(&mut budget)?.is_empty() {
            return Err(HttpError::Protocol("a chunk is longer than it says".to_string()));
        }
        self.is_first_chunk = false;
        let line = connection.line(&mut budget)?;
        let size = line.split(';').next().unwrap_or("").trim();
        if size.is_empty() || size.len() > 15 || !size.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(HttpError::Protocol("a bad chunk size".to_string()));
        }
        let size = u64::from_str_radix(size, 16).map_err(|_| HttpError::Protocol("a bad chunk size".to_string()))?;
        if size == 0 {
            while !connection.line(&mut budget)?.is_empty() {}
            self.framing = Framing::Done;
        } else {
            self.framing = Framing::Chunk(size);
        }
        Ok(())
    }

    /// Gives a connection back for the next request.
    fn keep(&mut self) {
        if let Some(connection) = self.connection.take() {
            if self.is_reusable && connection.start == connection.end {
                self.client.give(&self.key, connection);
            }
        }
    }

    /// The whole body as text, up to a limit.
    pub fn body(&mut self, limit: usize) -> Result<String, HttpError> {
        let mut all: Vec<u8> = Vec::new();
        loop {
            let bytes = self.chunk()?;
            if bytes.is_empty() {
                break;
            }
            if all.len() + bytes.len() > limit {
                return Err(HttpError::Protocol("the body is too long".to_string()));
            }
            all.extend_from_slice(&bytes);
        }
        String::from_utf8(all).map_err(|_| HttpError::Protocol("the body isn't UTF-8".to_string()))
    }

    /// Calls `each` with the data of every server-sent event, until it gives `false` or the body ends. An error
    /// from it ends this at once, and closes the connection.
    pub fn events<F: FnMut(&str) -> Result<bool, HttpError>>(
        &mut self,
        limit: usize,
        mut each: F,
    ) -> Result<(), HttpError> {
        let mut line: Vec<u8> = Vec::new();
        let mut data = String::new();
        let mut has_data = false;
        let mut goes_on = true;
        loop {
            let bytes = self.chunk()?;
            if bytes.is_empty() {
                return Ok(());
            }
            let mut rest: &[u8] = &bytes;
            // After the last event the body is read to its end, so that the connection can be kept.
            while goes_on && !rest.is_empty() {
                let end = match rest.iter().position(|&byte| byte == b'\n') {
                    Some(end) => end,
                    None => {
                        line.extend_from_slice(rest);
                        break;
                    }
                };
                line.extend_from_slice(&rest[..end]);
                rest = &rest[end + 1..];
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line.is_empty() {
                    if has_data {
                        goes_on = each(&data)?;
                    }
                    data.clear();
                    has_data = false;
                } else if line.starts_with(b"data:") {
                    let text = std::str::from_utf8(&line[5..])
                        .map_err(|_| HttpError::Protocol("an event isn't UTF-8".to_string()))?;
                    if has_data {
                        data.push('\n');
                    }
                    data.push_str(text.strip_prefix(' ').unwrap_or(text));
                    has_data = true;
                }
                line.clear();
            }
            if line.len() + data.len() > limit {
                return Err(HttpError::Protocol("an event is too long".to_string()));
            }
        }
    }
}

/// Connects to whichever address answers first. Each gets a quarter of a second before the next one is tried beside
/// it, so a network where IPv6 leads nowhere costs that much, and not a whole timeout.
fn first_of(addresses: &[SocketAddr], timeout: Duration) -> Result<TcpStream, String> {
    let (sender, answers) = channel();
    let mut why = "it has no address".to_string();
    let mut open = 0;
    for (i, address) in addresses.iter().enumerate() {
        if i + 1 == addresses.len() && open == 0 {
            // The usual case, which needs no thread.
            return TcpStream::connect_timeout(address, timeout).map_err(|error| error.to_string());
        }
        let (sender, address) = (sender.clone(), *address);
        std::thread::spawn(move || {
            let _ = sender.send(TcpStream::connect_timeout(&address, timeout));
        });
        open += 1;
        match answers.recv_timeout(Duration::from_millis(250)) {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => {
                why = error.to_string();
                open -= 1;
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {}
        }
    }
    while open > 0 {
        match answers.recv_timeout(timeout) {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => why = error.to_string(),
            Err(_) => break,
        }
        open -= 1;
    }
    Err(why)
}

type Idle = Mutex<Vec<(String, Connection)>>;

/// The idle connections of all clients, so that several models at one provider share them.
static IDLE: OnceLock<Arc<Idle>> = OnceLock::new();

/// Sends requests, and keeps idle connections for later ones. Threads may share it.
pub struct Client {
    idle: Arc<Idle>,
    connect_timeout: Duration,
    read_timeout: Duration,
    proxy: Option<Url>,
    no_proxy: Vec<String>,
}

fn setting(name: &str) -> String {
    if let Ok(value) = std::env::var(name) {
        return value;
    }
    std::env::var(name.to_ascii_lowercase()).unwrap_or(String::new())
}

impl Client {
    /// Takes a proxy for `https` from `HTTPS_PROXY`, except for the hosts in `NO_PROXY`.
    pub fn new() -> Client {
        let mut no_proxy = Vec::new();
        for host in setting("NO_PROXY").split(',') {
            let host = host.trim().trim_start_matches('.');
            if !host.is_empty() {
                no_proxy.push(host.to_string());
            }
        }
        let proxy = setting("HTTPS_PROXY");
        Client {
            idle: IDLE.get_or_init(|| Arc::new(Mutex::new(Vec::new()))).clone(),
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(300),
            proxy: if proxy.is_empty() { None } else { Url::parse(&proxy).ok() },
            no_proxy: no_proxy,
        }
    }

    /// How long to wait for a connection, and for the next bytes of an answer.
    pub fn timeouts(mut self, connect: Duration, read: Duration) -> Client {
        self.connect_timeout = connect;
        self.read_timeout = read;
        self
    }

    fn give(&self, key: &str, connection: Connection) {
        let mut idle = self.idle.lock().unwrap();
        if idle.len() < 512 {
            idle.push((key.to_string(), connection));
        }
    }

    fn take(&self, key: &str) -> Option<Connection> {
        let mut idle = self.idle.lock().unwrap();
        for i in 0..idle.len() {
            if idle[i].0.as_str() == key {
                let (_, connection) = idle.swap_remove(i);
                return Some(connection);
            }
        }
        None
    }

    fn proxy_for(&self, url: &Url) -> Option<&Url> {
        if !url.is_https {
            return None;
        }
        for host in self.no_proxy.iter() {
            if host.as_str() == "*" || url.host == *host || url.host.ends_with(&format!(".{}", host)) {
                return None;
            }
        }
        self.proxy.as_ref()
    }

    fn dial(&self, host: &str, port: u16) -> Result<TcpStream, HttpError> {
        let addresses =
            (host, port).to_socket_addrs().map_err(|error| HttpError::Connect(format!("{}: {}", host, error)))?;
        let addresses: Vec<SocketAddr> = addresses.collect();
        let stream = first_of(&addresses, self.connect_timeout)
            .map_err(|why| HttpError::Connect(format!("{}:{}: {}", host, port, why)))?;
        stream.set_nodelay(true).map_err(broken)?;
        stream.set_read_timeout(Some(self.read_timeout)).map_err(broken)?;
        stream.set_write_timeout(Some(self.read_timeout)).map_err(broken)?;
        Ok(stream)
    }

    fn connect(&self, url: &Url) -> Result<Connection, HttpError> {
        let stream = match self.proxy_for(url) {
            None => self.dial(&url.host, url.port)?,
            Some(proxy) => {
                if proxy.is_https {
                    return Err(HttpError::Connect("the proxy's URL has to be http://".to_string()));
                }
                let stream = self.dial(&proxy.host, proxy.port)?;
                let host = if url.host.contains(':') { format!("[{}]", url.host) } else { url.host.clone() };
                let mut tunnel = Connection::new(Box::new(Plain(stream.try_clone().map_err(broken)?)));
                // The tunnel's own answer is read a byte at a time, so nothing of what follows is lost.
                tunnel.buffer.truncate(1);
                let head = format!("CONNECT {}:{} HTTP/1.1\r\nHost: {}:{}\r\n\r\n", host, url.port, host, url.port);
                tunnel.stream.send(head.as_bytes()).map_err(broken)?;
                let mut budget = MAX_HEAD;
                let line = tunnel.line(&mut budget)?;
                if line.split(' ').nth(1) != Some("200") {
                    return Err(HttpError::Connect(format!("the proxy answered `{}`", line)));
                }
                while !tunnel.line(&mut budget)?.is_empty() {}
                stream
            }
        };
        if !url.is_https {
            return Ok(Connection::new(Box::new(Plain(stream))));
        }
        #[cfg(feature = "tls")]
        return Ok(Connection::new(crate::tls::wrap(stream, &url.host)?));
        #[cfg(not(feature = "tls"))]
        Err(HttpError::Tls("this build has no TLS: turn on the feature `tls`".to_string()))
    }

    /// Sends a request and reads the head of its answer.
    pub fn request(
        &self,
        method: &str,
        url: &Url,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<Response<'_>, HttpError> {
        let mut message = String::with_capacity(body.len() + 512);
        message.push_str(&format!("{} {} HTTP/1.1\r\nHost: {}\r\n", method, url.path, url.authority()));
        for (name, value) in headers.iter() {
            if value.bytes().any(|byte| (byte < 0x20 && byte != b'\t') || byte == 127) {
                return Err(HttpError::Protocol(format!("the header `{}` holds a control character", name)));
            }
            message.push_str(&format!("{}: {}\r\n", name, value));
        }
        message.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        message.push_str(body);

        let key = format!("{}://{}:{}", if url.is_https { "https" } else { "http" }, url.host, url.port);
        // A request never goes out twice, since the first may have taken effect. So an idle connection
        // that the server has closed is found before it is used.
        while let Some(mut connection) = self.take(&key) {
            if connection.stream.is_open() {
                connection.stream.send(message.as_bytes()).map_err(broken)?;
                return self.read_head(connection, key);
            }
        }
        let mut connection = self.connect(url)?;
        connection.stream.send(message.as_bytes()).map_err(broken)?;
        self.read_head(connection, key)
    }

    fn read_head(&self, mut connection: Connection, key: String) -> Result<Response<'_>, HttpError> {
        let mut budget = MAX_HEAD;
        loop {
            let line = connection.line(&mut budget)?;
            let mut parts = line.splitn(3, ' ');
            let version = parts.next().unwrap_or("");
            let status = parts.next().unwrap_or("").parse::<u16>().unwrap_or(0);
            if !version.starts_with("HTTP/1.") || status < 100 || status > 599 {
                return Err(HttpError::Protocol("no status line".to_string()));
            }
            let mut headers: Vec<(String, String)> = Vec::new();
            loop {
                let line = connection.line(&mut budget)?;
                if line.is_empty() {
                    break;
                }
                let at = line.find(':').ok_or(HttpError::Protocol("a header has no `:`".to_string()))?;
                headers.push((line[..at].to_ascii_lowercase(), line[at + 1..].trim().to_string()));
            }
            if status < 200 {
                continue;
            }
            let mut response = Response {
                status: status,
                headers: headers,
                connection: Some(connection),
                framing: Framing::UntilClose,
                is_reusable: version == "HTTP/1.1",
                is_first_chunk: true,
                client: self,
                key: key,
            };
            let is_chunked = match response.header("transfer-encoding") {
                None => false,
                Some(coding) if coding.eq_ignore_ascii_case("chunked") => true,
                Some(_) => return Err(HttpError::Protocol("an unknown transfer encoding".to_string())),
            };
            if status == 204 || status == 304 {
                response.framing = Framing::Done;
            } else if is_chunked {
                response.framing = Framing::Chunk(0);
            } else if let Some(length) = response.header("content-length") {
                let length =
                    length.parse::<u64>().map_err(|_| HttpError::Protocol("a bad content length".to_string()))?;
                response.framing = Framing::Length(length);
            } else {
                response.is_reusable = false;
            }
            if let Some(value) = response.header("connection") {
                if value.eq_ignore_ascii_case("close") {
                    response.is_reusable = false;
                }
            }
            return Ok(response);
        }
    }
}
