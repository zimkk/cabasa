//! Signing in to MCP servers, against one small server that is both the MCP server and the one for sign-ins.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use cabasa::Mcp;

type Seen = Arc<Mutex<Vec<String>>>;

fn request(socket: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    let mut byte = [0u8; 1];
    while !bytes.ends_with(b"\r\n\r\n") {
        if socket.read(&mut byte).ok()? == 0 {
            return None;
        }
        bytes.push(byte[0]);
    }
    let head = String::from_utf8(bytes).unwrap();
    let length = head.lines().find_map(|line| line.strip_prefix("Content-Length: ")).unwrap_or("0");
    let mut body = vec![0u8; length.parse().unwrap()];
    socket.read_exact(&mut body).ok()?;
    Some(format!("{}{}", head, String::from_utf8(body).unwrap()))
}

/// Tokens are `t1`, `t2` and so on. The server takes only the one that was given out last.
fn serve(issuer_says: Option<&'static str>) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let (base, all, given) = (url.clone(), seen.clone(), Arc::new(Mutex::new(0)));
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let (mut socket, base, all, given) = (socket.unwrap(), base.clone(), all.clone(), given.clone());
            std::thread::spawn(move || {
                while let Some(text) = request(&mut socket) {
                    all.lock().unwrap().push(text.clone());
                    let (status, body) = answer(&text, &base, issuer_says, &given);
                    let challenge =
                        format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"", base);
                    let head = format!(
                        "HTTP/1.1 {}\r\nWWW-Authenticate: {}\r\nContent-Type: application/json\r\n",
                        status, challenge
                    );
                    let _ = write!(socket, "{}Content-Length: {}\r\n\r\n{}", head, body.len(), body);
                }
            });
        }
    });
    (url, seen)
}

fn answer(text: &str, base: &str, issuer_says: Option<&str>, given: &Mutex<u32>) -> (&'static str, String) {
    let path = text.split(' ').nth(1).unwrap();
    match path {
        "/.well-known/oauth-protected-resource" => {
            let body = format!(r#"{{"resource":"{0}/mcp","authorization_servers":["{0}"]}}"#, base);
            ("200 OK", body)
        }
        "/.well-known/oauth-authorization-server" => {
            let issuer = issuer_says.unwrap_or(base);
            let ends = format!(
                r#""authorization_endpoint":"{0}/door","token_endpoint":"{0}/token","registration_endpoint":"{0}/new""#,
                base
            );
            let rest = r#""code_challenge_methods_supported":["S256"]"#;
            ("200 OK", format!(r#"{{"issuer":"{}",{},{}}}"#, issuer, ends, rest))
        }
        "/new" => ("201 Created", r#"{"client_id":"us"}"#.to_string()),
        "/token" => {
            let mut given = given.lock().unwrap();
            *given += 1;
            let body = format!(
                r#"{{"access_token":"t{0}","token_type":"Bearer","expires_in":3600,"refresh_token":"r{0}"}}"#,
                given
            );
            ("200 OK", body)
        }
        "/mcp" if text.contains(&format!("Authorization: Bearer t{}\r\n", given.lock().unwrap())) => {
            let tool = r#"{"name":"find","description":"Finds","inputSchema":{"type":"object","properties":{}}}"#;
            ("200 OK", format!(r#"{{"jsonrpc":"2.0","id":1,"result":{{"resultType":"complete","tools":[{}]}}}}"#, tool))
        }
        "/mcp" => ("401 Unauthorized", String::new()),
        _ => ("404 Not Found", String::new()),
    }
}

fn count(seen: &Seen, start: &str) -> usize {
    seen.lock().unwrap().iter().filter(|text| text.starts_with(start)).count()
}

#[test]
fn a_program_signs_in_as_itself() {
    let (url, seen) = serve(None);
    let place = format!("{}/mcp", url);
    let mcp = || Mcp::new(&place).machine(&url, "us", "very:secret", "notes");
    assert_eq!(mcp().tools().unwrap().len(), 1);
    let ask = seen.lock().unwrap().iter().find(|text| text.starts_with("POST /token")).unwrap().clone();
    assert!(ask.contains("grant_type=client_credentials&resource=http%3A%2F%2F127.0.0.1"), "{}", ask);
    assert!(ask.contains("scope=notes") && ask.contains("Authorization: Basic "), "{}", ask);
    assert!(!seen.lock().unwrap().iter().any(|text| text.starts_with("POST /mcp") && text.contains("secret")));

    // Without a sign-in it says what to do.
    let error = Mcp::new(&place).tools().err().unwrap();
    assert!(error.contains("wants a sign-in"), "{}", error);
    let given = Arc::new(Mutex::new(0));
    let asked = given.clone();
    let own = Mcp::new(&place).token(move || {
        *asked.lock().unwrap() += 1;
        Ok("t1".to_string())
    });
    assert_eq!(own.tools().unwrap().len(), 1);
    assert_eq!(*given.lock().unwrap(), 1);
}

#[test]
fn a_secret_goes_to_no_other_issuer() {
    let (url, seen) = serve(Some("https://elsewhere.example"));
    let error = Mcp::new(&format!("{}/mcp", url)).machine(&url, "us", "secret", "").tools().err().unwrap();
    assert!(error.contains("another issuer"), "{}", error);
    assert_eq!(count(&seen, "POST /token"), 0);
    let error = Mcp::new(&format!("{}/mcp", url)).machine("http://example.com", "us", "secret", "").tools();
    assert!(error.err().unwrap().contains("has to be https://"));
}

#[cfg(feature = "tls")]
#[test]
fn a_person_signs_in_once() {
    let home = format!("{}/signin", env!("CARGO_TARGET_TMPDIR"));
    let _ = std::fs::remove_dir_all(&home);
    // The other tests of this file don't read it.
    unsafe { std::env::set_var("CABASA_HOME", &home) };
    let (url, seen) = serve(None);
    let place = format!("{}/mcp", url);
    let error = Mcp::new(&place).signed_in().tools().err().unwrap();
    assert!(error.contains("cabasa login"), "{}", error);

    // This is what the browser does after the person said yes.
    let browse = |page: &str| {
        let part = |name: &str| {
            let rest = page.split_once(&format!("{}=", name)).unwrap().1;
            rest.split('&').next().unwrap().replace("%3A", ":").replace("%2F", "/")
        };
        assert!(page.contains("code_challenge_method=S256") && page.contains("resource=http"), "{}", page);
        let back = part("redirect_uri");
        let host = back.strip_prefix("http://").unwrap().split('/').next().unwrap().to_string();
        let state = part("state");
        std::thread::spawn(move || {
            // Someone else first, who doesn't know the state.
            for query in ["code=evil&state=guess".to_string(), format!("code=good&state={}", state)] {
                let mut socket = TcpStream::connect(&host).unwrap();
                write!(socket, "GET /callback?{} HTTP/1.1\r\nHost: x\r\n\r\n", query).unwrap();
                let _ = socket.read_to_end(&mut Vec::new());
            }
        });
    };
    cabasa::login(&place, "", &browse).unwrap();
    let asks: Vec<String> =
        seen.lock().unwrap().iter().filter(|text| text.starts_with("POST /token")).cloned().collect();
    assert!(asks.len() == 1 && asks[0].contains("code=good") && asks[0].contains("code_verifier="), "{:?}", asks);
    assert_eq!(Mcp::new(&place).signed_in().tools().unwrap().len(), 1);
    assert_eq!(count(&seen, "POST /token"), 1);

    // The server drops the token, so the agent renews it, and keeps the new one for the next.
    let file = std::fs::read_dir(&home).unwrap().flatten().map(|entry| entry.path());
    let file = { file }.find(|path| path.extension().is_some_and(|end| end == "json")).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("\"t1\"", "\"old\"")).unwrap();
    assert_eq!(Mcp::new(&place).signed_in().tools().unwrap().len(), 1);
    assert!(std::fs::read_to_string(&file).unwrap().contains("\"r2\""));
    assert_eq!(Mcp::new(&place).signed_in().tools().unwrap().len(), 1);
    assert_eq!(count(&seen, "POST /token"), 2);
    #[cfg(unix)]
    {
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);
    }
}
