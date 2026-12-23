//! TLS against `openssl s_server`, with certificates made here.
#![cfg(feature = "tls")]

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use cabasa::http::{Client, HttpError, Url};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn openssl(folder: &str, args: &str) {
    let output = Command::new("openssl").args(args.split(' ')).current_dir(folder).output().expect("openssl");
    assert!(output.status.success(), "{}: {}", args, String::from_utf8_lossy(&output.stderr));
}

fn certificate(folder: &str, name: &str, host: &str, days: &str) {
    let extension = format!("subjectAltName=DNS:{}", host);
    std::fs::write(format!("{}/{}.ext", folder, name), extension).unwrap();
    openssl(folder, &format!("req -newkey rsa:2048 -nodes -keyout {name}.key -out {name}.csr -subj /CN={host}"));
    openssl(
        folder,
        &format!("x509 -req -in {name}.csr -CA ca.pem -CAkey ca.key -out {name}.pem -days {days} -extfile {name}.ext"),
    );
}

/// Starts a server on a port that was free just now, and gives both.
fn server(folder: &str, args: &str) -> (Server, u16) {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let all = format!("s_server -accept {} -www -quiet {}", port, args);
    let child = Command::new("openssl")
        .args(all.split(' '))
        .current_dir(folder)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    (Server(child), port)
}

#[test]
fn only_a_certificate_for_this_host_is_taken() {
    let folder = std::env::temp_dir().join(format!("cabasa-tls-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.to_str().unwrap();
    openssl(folder, "req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -subj /CN=Test -days 30");
    certificate(folder, "good", "localhost", "30");
    certificate(folder, "other", "example.com", "30");
    openssl(
        folder,
        "req -x509 -newkey rsa:2048 -nodes -keyout self.key -out self.pem -subj /CN=localhost -days 30 -addext subjectAltName=DNS:localhost",
    );

    // This test is alone in its process, so nothing else reads the environment now.
    unsafe {
        std::env::set_var("SSL_CERT_FILE", format!("{}/ca.pem", folder));
        std::env::set_var("NO_PROXY", "localhost");
    }
    let ask = |port: u16| {
        let url = Url::parse(&format!("https://localhost:{}/", port)).unwrap();
        Client::new().request("GET", &url, &[], "").and_then(|mut response| response.body(1 << 20))
    };
    let (_good, good) = server(folder, "-cert good.pem -key good.key");
    let page = ask(good).unwrap();
    assert!(page.contains("TLSv1.3"), "{}", page);
    let (_other, other) = server(folder, "-cert other.pem -key other.key");
    let (_own, own) = server(folder, "-cert self.pem -key self.key");
    let (_old, old) = server(folder, "-cert good.pem -key good.key -tls1_1 -cipher ALL:@SECLEVEL=0");
    for port in [other, own, old] {
        let error = ask(port).unwrap_err();
        assert!(matches!(error, HttpError::Tls(_)), "{}", error);
        println!("{}", error);
    }
}
