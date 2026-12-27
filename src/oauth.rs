//! Signs in to MCP servers, by their protocol's rules for OAuth 2.1.
//!
//! A person signs in once with `cabasa login`, and agents use that until it is withdrawn. A program with no person
//! beside it signs in as itself, with a client id and a secret.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use crate::base64::base64;
use crate::http::{Client, Response, Url};
use crate::journal::now;
use crate::json::Json;
use crate::sha256::{hex, sha256};

const LIMIT: usize = 1024 * 1024;

type Function = dyn Fn() -> Result<String, String> + Send + Sync;

enum Source {
    /// Asked for each request.
    Function(Arc<Function>),
    Machine {
        issuer: String,
        id: String,
        secret: String,
        scope: String,
    },
    Login,
}

/// Where the token for a server comes from.
pub(crate) struct Access {
    source: Source,
    /// With the time when it ends.
    token: Mutex<Option<(String, u64)>>,
}

/// Text as a part of a URL or a form.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let code = if bytes[i] == b'%' { text.get(i + 1..i + 3) } else { None };
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn form(fields: &[(&str, &str)]) -> String {
    let pairs: Vec<String> = fields.iter().map(|(name, value)| format!("{}={}", name, escape(value))).collect();
    pairs.join("&")
}

fn field(query: &str, name: &str) -> Option<String> {
    query.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, v)| unescape(v))
}

/// A parameter of a `WWW-Authenticate` header.
fn parameter(header: &str, name: &str) -> Option<String> {
    let start = header.find(&format!("{}=\"", name))? + name.len() + 2;
    let rest = &header[start..];
    Some(rest[..rest.find('"')?].to_string())
}

/// Secrets go only over HTTPS, or to this machine.
fn safe_url(text: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|error| error.to_string())?;
    if url.is_https || matches!(url.host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        Ok(url)
    } else {
        Err(format!("{} has to be https://", text))
    }
}

/// The parts before and from the path.
fn split(url: &str) -> (&str, &str) {
    let start = url.find("://").map(|at| at + 3).unwrap_or(0);
    let at = url[start..].find('/').map(|at| start + at).unwrap_or(url.len());
    (&url[..at], url[at..].trim_end_matches('/'))
}

fn read_json(response: &mut Response<'_>) -> Result<Json, String> {
    let status = response.status;
    let body = response.body(LIMIT).map_err(|error| error.to_string())?;
    let json = Json::parse(&body).unwrap_or(Json::Null);
    if status < 300 {
        return Ok(json);
    }
    let why = if json.text("error_description").is_empty() { "error" } else { "error_description" };
    Err(format!("HTTP {} {}", status, json.text(why)))
}

fn get(client: &Client, url: &str) -> Result<Json, String> {
    let headers = [("Accept", "application/json")];
    let mut response = client.request("GET", &safe_url(url)?, &headers, "").map_err(|error| error.to_string())?;
    read_json(&mut response).map_err(|why| format!("{}: {}", url, why))
}

/// What a server for sign-ins says about itself.
fn metadata(client: &Client, issuer: &str) -> Result<Json, String> {
    let (origin, path) = split(issuer);
    let mut places = vec![
        format!("{}/.well-known/oauth-authorization-server{}", origin, path),
        format!("{}/.well-known/openid-configuration{}", origin, path),
    ];
    if !path.is_empty() {
        places.push(format!("{}{}/.well-known/openid-configuration", origin, path));
    }
    let mut last = String::new();
    for place in places.iter() {
        match get(client, place) {
            // Or one server could pass itself off as another.
            Ok(json) if json.text("issuer") == issuer => return Ok(json),
            Ok(_) => return Err(format!("{} speaks for another issuer than {}", place, issuer)),
            Err(why) => last = why,
        }
    }
    Err(format!("no sign-in at {}: {}", issuer, last))
}

/// Asks for a token, and gives the answer.
fn ask(client: &Client, about: &Json, fields: &[(&str, &str)], id: &str, secret: &str) -> Result<Json, String> {
    let url = safe_url(about.text("token_endpoint"))?;
    let mut fields = fields.to_vec();
    let mut headers = vec![("Content-Type", "application/x-www-form-urlencoded"), ("Accept", "application/json")];
    let methods = about.get("token_endpoint_auth_methods_supported").and_then(|all| all.as_array());
    let takes_basic = methods.is_none_or(|all| all.iter().any(|one| one.as_str() == Some("client_secret_basic")));
    let basic = format!("Basic {}", base64(format!("{}:{}", escape(id), escape(secret)).as_bytes()));
    if !secret.is_empty() && takes_basic {
        headers.push(("Authorization", &basic));
    } else {
        fields.push(("client_id", id));
        if !secret.is_empty() {
            fields.push(("client_secret", secret));
        }
    }
    let mut response = client.request("POST", &url, &headers, &form(&fields)).map_err(|error| error.to_string())?;
    let json = read_json(&mut response)?;
    if json.text("access_token").is_empty() || !json.text("token_type").eq_ignore_ascii_case("bearer") {
        return Err("no bearer token came back".to_string());
    }
    Ok(json)
}

/// When a token has to be replaced, which is a little before it ends.
fn end_of(answer: &Json) -> u64 {
    match answer.get("expires_in").and_then(|seconds| seconds.as_u64()) {
        Some(seconds) => now() + seconds.saturating_sub(30).saturating_mul(1000),
        None => u64::MAX,
    }
}

/// Where the sign-in for a server is kept.
fn place(server: &str) -> Result<String, String> {
    let setting = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let folder = match setting("CABASA_HOME") {
        Some(folder) => folder,
        None => {
            let home = setting("HOME").or(setting("USERPROFILE")).ok_or("set CABASA_HOME or HOME".to_string())?;
            format!("{}/.cabasa", home)
        }
    };
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {}", folder, error))?;
    Ok(format!("{}/{}.json", folder, &hex(&sha256(&[server.as_bytes()]))[..16]))
}

/// Makes a file that only its owner can read.
fn save(path: &str, json: &Json) -> Result<(), String> {
    let fail = |error: std::io::Error| format!("{}: {}", path, error);
    let fresh = format!("{}.new", path);
    let _ = std::fs::remove_file(&fresh);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&fresh).map_err(fail)?;
    file.write_all(json.to_string().as_bytes()).map_err(fail)?;
    file.sync_data().map_err(fail)?;
    drop(file);
    std::fs::rename(&fresh, path).map_err(fail)
}

/// Uses the kept sign-in, and renews it if it has ended.
fn from_login(client: &Client, server: &str, refused: &str) -> Result<(String, u64), String> {
    let path = place(server)?;
    let hint = format!("sign in first: cabasa login {}", server);
    // A token to renew with is often good only once. So one process at a time does this.
    let _lock = crate::lock::wait(&path)?;
    let text = std::fs::read_to_string(&path).map_err(|_| hint.clone())?;
    let mut kept = Json::parse(&text).map_err(|error| format!("{}: {}", path, error))?;
    let (token, end) = (kept.text("access").to_string(), kept.count("end"));
    if now() < end && token != refused {
        return Ok((token, end));
    }
    let renewal = kept.text("refresh").to_string();
    if renewal.is_empty() {
        return Err(format!("the sign-in has ended; {}", hint));
    }
    let fields =
        [("grant_type", "refresh_token"), ("refresh_token", renewal.as_str()), ("resource", kept.text("resource"))];
    let answer = ask(client, &kept, &fields, kept.text("client_id"), kept.text("client_secret"))
        .map_err(|why| format!("the sign-in can't be renewed: {}; {}", why, hint))?;
    let (token, end) = (answer.text("access_token").to_string(), end_of(&answer));
    kept.set("access", Json::str(&token));
    kept.set("end", Json::from_u64(end.min(i64::MAX as u64)));
    if !answer.text("refresh_token").is_empty() {
        kept.set("refresh", Json::str(answer.text("refresh_token")));
    }
    save(&path, &kept)?;
    Ok((token, end))
}

impl Access {
    pub fn function(function: Arc<Function>) -> Access {
        Access { source: Source::Function(function), token: Mutex::new(None) }
    }

    pub fn machine(issuer: &str, id: &str, secret: &str, scope: &str) -> Access {
        let (issuer, id) = (issuer.to_string(), id.to_string());
        let source = Source::Machine { issuer: issuer, id: id, secret: secret.to_string(), scope: scope.to_string() };
        Access { source: source, token: Mutex::new(None) }
    }

    pub fn login() -> Access {
        Access { source: Source::Login, token: Mutex::new(None) }
    }

    /// A token for this server. `refused` is one that it didn't take, or empty.
    pub fn token(&self, client: &Client, server: &str, refused: &str) -> Result<String, String> {
        if let Source::Function(function) = &self.source {
            return function();
        }
        safe_url(server)?;
        let mut kept = self.token.lock().unwrap();
        if let Some((token, end)) = &*kept {
            if now() < *end && token.as_str() != refused {
                return Ok(token.clone());
            }
        }
        let (token, end) = match &self.source {
            Source::Machine { issuer, id, secret, scope } => {
                let about = metadata(client, issuer)?;
                let mut fields = vec![("grant_type", "client_credentials"), ("resource", server)];
                if !scope.is_empty() {
                    fields.push(("scope", scope));
                }
                let answer = ask(client, &about, &fields, id, secret)
                    .map_err(|why| format!("can't sign in at {}: {}", issuer, why))?;
                (answer.text("access_token").to_string(), end_of(&answer))
            }
            _ => from_login(client, server, refused)?,
        };
        *kept = Some((token.clone(), end));
        Ok(token)
    }
}

/// What a server says about where to sign in: its own name for itself, the issuer, and the scopes to ask for.
fn find_issuer(client: &Client, server: &str) -> Result<(String, String, String), String> {
    let headers = [("Content-Type", "application/json"), ("Accept", "application/json, text/event-stream")];
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
    let response = client.request("POST", &safe_url(server)?, &headers, body).map_err(|error| error.to_string())?;
    let challenge = response.header("www-authenticate").unwrap_or("").to_string();
    drop(response);
    let (origin, path) = split(server);
    let places = match parameter(&challenge, "resource_metadata") {
        Some(place) => vec![place],
        None => vec![
            format!("{}/.well-known/oauth-protected-resource{}", origin, path),
            format!("{}/.well-known/oauth-protected-resource", origin),
        ],
    };
    let mut last = String::new();
    for place in places.iter() {
        let about = match get(client, place) {
            Ok(about) => about,
            Err(why) => {
                last = why;
                continue;
            }
        };
        // A server may speak for what is below its address, and for nothing else.
        let resource = about.text("resource").to_string();
        let (its_origin, its_path) = split(&resource);
        let is_above = path == its_path || path.starts_with(&format!("{}/", its_path));
        if !its_origin.eq_ignore_ascii_case(origin) || !is_above {
            return Err(format!("{} is about {}, and not about {}", place, resource, server));
        }
        let issuer = about.at("authorization_servers.0").and_then(|issuer| issuer.as_str()).unwrap_or("").to_string();
        let scope = match parameter(&challenge, "scope") {
            Some(scope) => scope,
            None => {
                let all = about.get("scopes_supported").and_then(|all| all.as_array()).cloned().unwrap_or_default();
                all.iter().filter_map(|scope| scope.as_str()).collect::<Vec<_>>().join(" ")
            }
        };
        return Ok((resource, issuer, scope));
    }
    Err(format!("{} doesn't say where to sign in: {}", server, last))
}

/// Waits for the browser to come back, and gives the query that it brings.
fn wait_for_browser(listener: &TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut socket, _) = listener.accept().map_err(|error| error.to_string())?;
        let _ = socket.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 2048];
        while !bytes.windows(4).any(|part| part == b"\r\n\r\n") && bytes.len() < 32 * 1024 {
            match socket.read(&mut buffer) {
                Ok(count) if count > 0 => bytes.extend_from_slice(&buffer[..count]),
                _ => break,
            }
        }
        let text = String::from_utf8_lossy(&bytes).to_string();
        let target = text.split(' ').nth(1).unwrap_or("");
        let query = target.strip_prefix("/callback?").unwrap_or("");
        // Whoever else opens this address doesn't know the state.
        let is_ours = field(query, "state").as_deref() == Some(state);
        let (status, page) = if is_ours {
            ("200 OK", "You can close this page and go back to the terminal.")
        } else {
            ("404 Not Found", "Nothing is here.")
        };
        let answer = format!(
            "HTTP/1.1 {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            status,
            page.len(),
            page
        );
        let _ = socket.write_all(answer.as_bytes());
        if is_ours {
            return Ok(query.to_string());
        }
    }
}

fn random() -> Result<String, String> {
    #[cfg(feature = "tls")]
    return Ok(hex(&crate::tls::random().map_err(|error| error.to_string())?));
    #[cfg(not(feature = "tls"))]
    Err("signing in needs the feature `tls`".to_string())
}

/// Signs a person in to an MCP server, for `Mcp::signed_in`. `show` gets the address to open in a browser.
///
/// `client_id` is for a server that wants its clients registered beforehand, and else empty.
pub fn login(server: &str, client_id: &str, show: &dyn Fn(&str)) -> Result<(), String> {
    let client = Client::new();
    let (resource, issuer, scope) = find_issuer(&client, server)?;
    let about = metadata(&client, &issuer)?;
    let takes = about.get("code_challenge_methods_supported").and_then(|all| all.as_array());
    if !takes.is_some_and(|all| all.iter().any(|one| one.as_str() == Some("S256"))) {
        return Err(format!("{} lacks PKCE, so signing in there isn't safe", issuer));
    }
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let back = format!("http://127.0.0.1:{}/callback", port);
    let (mut id, mut secret) = (client_id.to_string(), String::new());
    if id.is_empty() {
        let endpoint = about.text("registration_endpoint");
        if endpoint.is_empty() {
            return Err(format!("{} wants a registered client: cabasa login {} <client id>", issuer, server));
        }
        let all = |items: &[&str]| Json::Array(items.iter().map(|item| Json::str(item)).collect());
        let us = Json::object(vec![
            ("client_name", Json::str("Cabasa")),
            ("application_type", Json::str("native")),
            ("redirect_uris", all(&[back.as_str()])),
            ("grant_types", all(&["authorization_code", "refresh_token"])),
            ("response_types", all(&["code"])),
            ("token_endpoint_auth_method", Json::str("none")),
        ]);
        let headers = [("Content-Type", "application/json"), ("Accept", "application/json")];
        let mut response = client
            .request("POST", &safe_url(endpoint)?, &headers, &us.to_string())
            .map_err(|error| error.to_string())?;
        let made = read_json(&mut response).map_err(|why| format!("{} doesn't take us: {}", issuer, why))?;
        id = made.text("client_id").to_string();
        secret = made.text("client_secret").to_string();
    }
    let (state, verifier) = (random()?, random()?);
    let challenge = base64(&sha256(&[verifier.as_bytes()])).replace('+', "-").replace('/', "_").replace('=', "");
    let mut fields = vec![
        ("response_type", "code"),
        ("client_id", id.as_str()),
        ("redirect_uri", back.as_str()),
        ("state", state.as_str()),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("resource", resource.as_str()),
    ];
    if !scope.is_empty() {
        fields.push(("scope", scope.as_str()));
    }
    let door = about.text("authorization_endpoint");
    safe_url(door)?;
    show(&format!("{}{}{}", door, if door.contains('?') { '&' } else { '?' }, form(&fields)));

    let query = wait_for_browser(&listener, &state)?;
    let is_named = about.get("authorization_response_iss_parameter_supported") == Some(&Json::Bool(true));
    match field(&query, "iss") {
        Some(name) if name != issuer => return Err("the answer comes from another issuer".to_string()),
        None if is_named => return Err("the answer doesn't say who it is from".to_string()),
        _ => {}
    }
    let code = match field(&query, "code") {
        Some(code) => code,
        None => return Err(format!("it was refused: {}", field(&query, "error").unwrap_or_default())),
    };
    let fields = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", back.as_str()),
        ("code_verifier", verifier.as_str()),
        ("resource", resource.as_str()),
    ];
    let answer = ask(&client, &about, &fields, &id, &secret)?;
    let kept = Json::object(vec![
        ("server", Json::str(server)),
        ("resource", Json::str(&resource)),
        ("issuer", Json::str(&issuer)),
        ("token_endpoint", Json::str(about.text("token_endpoint"))),
        (
            "token_endpoint_auth_methods_supported",
            about.get("token_endpoint_auth_methods_supported").cloned().unwrap_or(Json::Null),
        ),
        ("client_id", Json::str(&id)),
        ("client_secret", Json::str(&secret)),
        ("access", Json::str(answer.text("access_token"))),
        ("refresh", Json::str(answer.text("refresh_token"))),
        ("end", Json::from_u64(end_of(&answer).min(i64::MAX as u64))),
    ]);
    save(&place(server)?, &kept)
}
