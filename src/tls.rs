//! TLS through the system's OpenSSL 3. Certificates and host names are always checked, and no setting turns
//! that off. It trusts the system's authorities. `SSL_CERT_FILE` and
//! `SSL_CERT_DIR` each replace one of the two places where those are kept.
//!
//! This is the one module with `unsafe` code. No theorem covers a program that uses it, since OpenSSL is C.

use std::ffi::{CString, c_char, c_int, c_long, c_ulong, c_void};
use std::io;
use std::net::{IpAddr, TcpStream};
use std::ptr;
use std::sync::OnceLock;

use crate::http::{HttpError, Stream};

#[cfg(unix)]
fn number_of(socket: &TcpStream) -> c_int {
    std::os::fd::AsRawFd::as_raw_fd(socket)
}

/// OpenSSL takes the socket as an `int` here too, which Windows' own numbers fit.
#[cfg(windows)]
fn number_of(socket: &TcpStream) -> c_int {
    std::os::windows::io::AsRawSocket::as_raw_socket(socket) as c_int
}

/// The authorities that Windows trusts, which aren't in files.
#[cfg(windows)]
fn add_system_store(context: *mut c_void) -> bool {
    unsafe extern "C" {
        fn SSL_CTX_load_verify_store(context: *mut c_void, uri: *const c_char) -> c_int;
        fn SSL_CTX_load_verify_file(context: *mut c_void, path: *const c_char) -> c_int;
    }
    match std::env::var("SSL_CERT_FILE").ok().and_then(|path| CString::new(path).ok()) {
        Some(path) => unsafe { SSL_CTX_load_verify_file(context, path.as_ptr()) == 1 },
        None => unsafe { SSL_CTX_load_verify_store(context, c"org.openssl.winstore://".as_ptr()) == 1 },
    }
}

unsafe extern "C" {
    fn TLS_client_method() -> *const c_void;
    fn SSL_CTX_new(method: *const c_void) -> *mut c_void;
    fn SSL_CTX_ctrl(context: *mut c_void, command: c_int, number: c_long, pointer: *mut c_void) -> c_long;
    fn SSL_CTX_set_default_verify_paths(context: *mut c_void) -> c_int;
    fn SSL_CTX_set_verify(context: *mut c_void, mode: c_int, callback: *const c_void);
    fn SSL_new(context: *mut c_void) -> *mut c_void;
    fn SSL_free(ssl: *mut c_void);
    fn SSL_set1_host(ssl: *mut c_void, name: *const c_char) -> c_int;
    fn SSL_ctrl(ssl: *mut c_void, command: c_int, number: c_long, pointer: *mut c_void) -> c_long;
    fn SSL_set_fd(ssl: *mut c_void, socket: c_int) -> c_int;
    fn SSL_connect(ssl: *mut c_void) -> c_int;
    fn SSL_read(ssl: *mut c_void, buffer: *mut c_void, count: c_int) -> c_int;
    fn SSL_write(ssl: *mut c_void, buffer: *const c_void, count: c_int) -> c_int;
    fn SSL_get_error(ssl: *const c_void, result: c_int) -> c_int;
    fn SSL_get_verify_result(ssl: *const c_void) -> c_long;
    fn X509_verify_cert_error_string(code: c_long) -> *const c_char;
    fn ERR_get_error() -> c_ulong;
    fn ERR_error_string_n(code: c_ulong, buffer: *mut c_char, size: usize);
    fn ERR_clear_error();
    fn RAND_bytes(buffer: *mut u8, count: c_int) -> c_int;
}

const VERIFY_PEER: c_int = 1;
const SET_MIN_VERSION: c_int = 123;
const TLS_1_2: c_long = 0x0303;
const SET_SERVER_NAME: c_int = 55;
const ZERO_RETURN: c_int = 6;
const WANT_READ: c_int = 2;
const WANT_WRITE: c_int = 3;
const SYSCALL: c_int = 5;

/// What a read or a write failed with, by OpenSSL's code for it.
fn failed(code: c_int) -> io::Error {
    match code {
        WANT_READ | WANT_WRITE => io::Error::new(io::ErrorKind::TimedOut, "it took too long"),
        SYSCALL => io::Error::other("the other side is gone"),
        // Includes a close with no notice, which could be an attacker cutting the answer short.
        _ => io::Error::other(last_error()),
    }
}

struct Context(*mut c_void);

// OpenSSL counts a context's users atomically, and ours never changes after `context` makes it.
unsafe impl Send for Context {}
unsafe impl Sync for Context {}

static CONTEXT: OnceLock<Result<Context, String>> = OnceLock::new();

/// The oldest error in OpenSSL's queue, which it then empties.
fn last_error() -> String {
    let mut text = [0u8; 256];
    unsafe {
        let code = ERR_get_error();
        if code == 0 {
            return "no reason given".to_string();
        }
        ERR_error_string_n(code, text.as_mut_ptr() as *mut c_char, text.len());
        ERR_clear_error();
    }
    let end = text.iter().position(|&byte| byte == 0).unwrap_or(text.len());
    String::from_utf8_lossy(&text[..end]).to_string()
}

fn context() -> Result<*mut c_void, HttpError> {
    let made = CONTEXT.get_or_init(|| unsafe {
        let context = SSL_CTX_new(TLS_client_method());
        if context.is_null() {
            return Err(last_error());
        }
        if SSL_CTX_ctrl(context, SET_MIN_VERSION, TLS_1_2, ptr::null_mut()) != 1
            || SSL_CTX_set_default_verify_paths(context) != 1
        {
            return Err(last_error());
        }
        #[cfg(windows)]
        if !add_system_store(context) {
            return Err(format!("can't use Windows' certificates, which needs OpenSSL 3.2: {}", last_error()));
        }
        SSL_CTX_set_verify(context, VERIFY_PEER, ptr::null());
        Ok(Context(context))
    });
    match made {
        Ok(context) => Ok(context.0),
        Err(why) => Err(HttpError::Tls(why.clone())),
    }
}

/// Bytes that nobody can guess.
pub fn random() -> Result<[u8; 32], HttpError> {
    let mut bytes = [0u8; 32];
    if unsafe { RAND_bytes(bytes.as_mut_ptr(), 32) } != 1 {
        return Err(HttpError::Tls(last_error()));
    }
    Ok(bytes)
}

struct Tls {
    ssl: *mut c_void,
    /// Closed after `ssl` is freed.
    socket: TcpStream,
}

// Only one thread at a time has a `Tls`, and OpenSSL ties no connection to a thread.
unsafe impl Send for Tls {}

impl Drop for Tls {
    fn drop(&mut self) {
        unsafe { SSL_free(self.ssl) }
    }
}

/// Does the handshake, and fails unless the certificate is valid for `host`.
pub fn wrap(socket: TcpStream, host: &str) -> Result<Box<dyn Stream>, HttpError> {
    let context = context()?;
    let name = CString::new(host).map_err(|_| HttpError::Tls("a host name with a zero byte".to_string()))?;
    unsafe {
        ERR_clear_error();
        let ssl = SSL_new(context);
        if ssl.is_null() {
            return Err(HttpError::Tls(last_error()));
        }
        let tls = Tls { ssl: ssl, socket: socket };
        if SSL_set1_host(ssl, name.as_ptr()) != 1 {
            return Err(HttpError::Tls(last_error()));
        }
        // An address isn't sent as a server's name (RFC 6066).
        if host.parse::<IpAddr>().is_err() && SSL_ctrl(ssl, SET_SERVER_NAME, 0, name.as_ptr() as *mut c_void) != 1 {
            return Err(HttpError::Tls(last_error()));
        }
        if SSL_set_fd(ssl, number_of(&tls.socket)) != 1 {
            return Err(HttpError::Tls(last_error()));
        }
        if SSL_connect(ssl) != 1 {
            let verdict = SSL_get_verify_result(ssl);
            if verdict != 0 {
                let text = std::ffi::CStr::from_ptr(X509_verify_cert_error_string(verdict));
                return Err(HttpError::Tls(format!("{}: {}", host, text.to_string_lossy())));
            }
            return Err(HttpError::Tls(format!("{}: {}", host, last_error())));
        }
        Ok(Box::new(tls))
    }
}

fn at_most_int(count: usize) -> c_int {
    if count > 0x4000_0000 { 0x4000_0000 } else { count as c_int }
}

impl Stream for Tls {
    fn is_open(&mut self) -> bool {
        // What waits here can be a session ticket, which is no sign of a close.
        crate::http::glance(&self.socket) != Some(0)
    }

    fn receive(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        unsafe {
            ERR_clear_error();
            let count = SSL_read(self.ssl, buffer.as_mut_ptr() as *mut c_void, at_most_int(buffer.len()));
            if count > 0 {
                return Ok(count as usize);
            }
            match SSL_get_error(self.ssl, count) {
                ZERO_RETURN => Ok(0),
                code => Err(failed(code)),
            }
        }
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut rest = bytes;
        while !rest.is_empty() {
            unsafe {
                ERR_clear_error();
                let count = SSL_write(self.ssl, rest.as_ptr() as *const c_void, at_most_int(rest.len()));
                if count <= 0 {
                    return Err(failed(SSL_get_error(self.ssl, count)));
                }
                rest = &rest[count as usize..];
            }
        }
        Ok(())
    }
}
