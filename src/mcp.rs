//! Tools from an MCP server, over HTTP or from a program on this machine.
//!
//! It speaks the stateless protocol of 2026-07-28, and falls back to 2025-11-25 with its sessions for servers
//! that don't know the new one. A program is asked for the older one first, which nearly all of them know.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use crate::base64::base64;
use crate::http::{Client, Url};
use crate::json::Json;
use crate::oauth::Access;
use crate::sha256::{hex, sha256};
use crate::tool::Tool;

const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
const LIMIT: usize = 32 * 1024 * 1024;

/// A server, and which of its tools to take.
///
/// What a server says about its own tools isn't trusted. So every tool counts as one that writes, and asks by
/// default, unless `reads` names it.
pub struct Mcp {
    server: Server,
    prefix: String,
    only: Vec<String>,
    reads: Vec<String>,
    pin: String,
}

struct Server {
    client: Client,
    url: String,
    headers: Vec<(String, String)>,
    access: Option<Access>,
    mode: Mutex<Mode>,
    /// The next request's id. A session needs a new one for each.
    next_id: AtomicI64,
    #[cfg(feature = "process")]
    program: Option<Program>,
    /// How long a program may take for an answer.
    #[cfg(feature = "process")]
    longest: std::time::Duration,
}

#[cfg(feature = "process")]
struct Program {
    name: String,
    args: Vec<String>,
    variables: Vec<(String, String)>,
    running: Mutex<Option<Arc<crate::process::Process>>>,
}

#[derive(Clone, PartialEq)]
enum Mode {
    Unknown,
    Modern,
    /// The session's id, which is empty if the server gave none.
    Legacy(String),
}

enum Failure {
    /// The server seems to want the older protocol.
    Old,
    /// The session is over, and the request wasn't done.
    Expired,
    /// The server didn't take this token, and did nothing.
    Denied(String),
    Other(String),
}

/// A value as MCP puts it into a header.
fn header_value(text: &str) -> String {
    let is_plain = text.bytes().all(|byte| (0x20..0x7f).contains(&byte))
        && text.trim() == text
        && !(text.starts_with("=?base64?") && text.ends_with("?="));
    if is_plain { text.to_string() } else { format!("=?base64?{}?=", base64(text.as_bytes())) }
}

/// The input fields that a tool wants repeated in headers, as paths and header names.
fn mirrored(schema: &Json) -> Result<Vec<(String, String)>, String> {
    let mut found: Vec<(String, String)> = Vec::new();
    find_mirrored(schema, "", &mut found)?;
    for (i, (_, name)) in found.iter().enumerate() {
        if found[..i].iter().any(|(_, other)| other.eq_ignore_ascii_case(name)) {
            return Err(format!("two fields share the header {}", name));
        }
    }
    Ok(found)
}

fn find_mirrored(schema: &Json, path: &str, found: &mut Vec<(String, String)>) -> Result<(), String> {
    let fields = match schema.get("properties") {
        Some(Json::Object(fields)) => fields,
        _ => return Ok(()),
    };
    for (name, field) in fields.iter() {
        let path = if path.is_empty() { name.clone() } else { format!("{}\n{}", path, name) };
        if let Some(header) = field.get("x-mcp-header") {
            let header = header.as_str().unwrap_or("");
            let is_token = header.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
            if header.is_empty() || !is_token {
                return Err("a bad x-mcp-header".to_string());
            }
            if !matches!(field.text("type"), "string" | "integer" | "boolean") {
                return Err(format!("the header {} isn't for a simple value", header));
            }
            found.push((path.clone(), header.to_string()));
        }
        find_mirrored(field, &path, found)?;
    }
    Ok(())
}

impl Server {
    /// Posts one message, and gives its result. For a notice that is `Null`.
    fn post(
        &self,
        mode: &Mode,
        method: &str,
        params: Json,
        extra: &[(String, String)],
        session: &mut String,
        refused: &str,
    ) -> Result<Json, Failure> {
        let other = |why: String| Failure::Other(why);
        let url = Url::parse(&self.url).map_err(|error| other(error.to_string()))?;
        let is_modern = !matches!(mode, Mode::Legacy(_));
        let is_notice = method.starts_with("notifications/");
        let mut params = params;
        let mut headers: Vec<(String, String)> = self.headers.clone();
        let mut token = String::new();
        if let Some(access) = &self.access {
            token = access.token(&self.client, &self.url, refused).map_err(other)?;
            headers.push(("Authorization".to_string(), format!("Bearer {}", token)));
        }
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
        headers.push(("Accept".to_string(), "application/json, text/event-stream".to_string()));
        if is_modern {
            headers.push(("MCP-Protocol-Version".to_string(), MODERN.to_string()));
            headers.push(("Mcp-Method".to_string(), method.to_string()));
            if method == "tools/call" {
                headers.push(("Mcp-Name".to_string(), header_value(params.text("name"))));
            }
            headers.extend_from_slice(extra);
            add_meta(&mut params);
        } else if method != "initialize" {
            headers.push(("MCP-Protocol-Version".to_string(), LEGACY.to_string()));
        }
        if let Mode::Legacy(id) = mode {
            if !id.is_empty() {
                headers.push(("Mcp-Session-Id".to_string(), id.clone()));
            }
        }
        let mut message = vec![("jsonrpc", Json::str("2.0")), ("method", Json::str(method)), ("params", params)];
        if !is_notice {
            message.insert(1, ("id", Json::Int(self.next_id.fetch_add(1, Ordering::Relaxed))));
        }
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        for (name, value) in headers.iter() {
            pairs.push((name.as_str(), value.as_str()));
        }
        let body = Json::object(message).to_string();
        let mut response = self
            .client
            .request("POST", &url, &pairs, &body)
            .map_err(|error| other(format!("the MCP server failed: {}", error)))?;
        let status = response.status;
        if status == 401 && !token.is_empty() {
            return Err(Failure::Denied(token));
        }
        if status == 401 {
            let hint = "the MCP server wants a sign-in: use `signed_in`, `machine`, `token` or `header`";
            return Err(other(hint.to_string()));
        }
        if let Some(id) = response.header("mcp-session-id") {
            *session = id.to_string();
        }
        if is_notice && status < 300 {
            let _ = response.body(LIMIT);
            return Ok(Json::Null);
        }
        let is_stream = match response.header("content-type") {
            Some(kind) => kind.to_ascii_lowercase().starts_with("text/event-stream"),
            None => false,
        };
        let mut answer = Json::Null;
        if is_stream {
            // Notices come first, and the answer to our request last.
            let read = response.events(LIMIT, |data| match Json::parse(data) {
                Ok(json) if json.get("result").is_some() || json.get("error").is_some() => {
                    answer = json;
                    Ok(false)
                }
                _ => Ok(true),
            });
            if answer == Json::Null {
                read.map_err(|error| other(format!("the MCP server failed: {}", error)))?;
            }
        } else {
            let body = response.body(LIMIT).map_err(|error| other(format!("the MCP server failed: {}", error)))?;
            answer = Json::parse(&body).unwrap_or(Json::Null);
        }
        if let Some(result) = answer.get("result") {
            return Ok(result.clone());
        }
        let code = answer.at("error.code").and_then(|code| code.as_i64()).unwrap_or(0);
        if is_modern
            && *mode == Mode::Unknown
            && matches!(status, 400 | 404 | 405)
            && !(-32022..=-32020).contains(&code)
        {
            return Err(Failure::Old);
        }
        if let (404, Mode::Legacy(id)) = (status, mode) {
            if !id.is_empty() {
                return Err(Failure::Expired);
            }
        }
        match answer.at("error.message").and_then(|text| text.as_str()) {
            Some(text) => Err(other(format!("the MCP server says: {}", text))),
            None => Err(other(format!("the MCP server gave no answer (HTTP {})", status))),
        }
    }

    fn open_session(&self, refused: &str) -> Result<Mode, String> {
        let mut id = String::new();
        let mut ignored = String::new();
        self.post(&Mode::Legacy(String::new()), "initialize", greeting(), &[], &mut id, refused).map_err(tell)?;
        let mode = Mode::Legacy(id);
        self.post(&mode, "notifications/initialized", Json::Object(Vec::new()), &[], &mut ignored, refused)
            .map_err(tell)?;
        Ok(mode)
    }

    fn ask(&self, method: &str, params: Json, extra: &[(String, String)]) -> Result<Json, String> {
        #[cfg(feature = "process")]
        if let Some(program) = &self.program {
            return self.ask_program(program, method, params);
        }
        // It tries again with the older protocol, a new session or a new token. In each case the server
        // refused the request before, so nothing happens twice.
        let mut mode = self.mode.lock().unwrap().clone();
        let mut tries = 0;
        let mut refused = String::new();
        loop {
            tries += 1;
            let mut ignored = String::new();
            match self.post(&mode, method, params.clone(), extra, &mut ignored, &refused) {
                Ok(result) => {
                    if mode == Mode::Unknown {
                        mode = Mode::Modern;
                    }
                    *self.mode.lock().unwrap() = mode;
                    return Ok(result);
                }
                Err(Failure::Old) | Err(Failure::Expired) if tries < 4 => mode = self.open_session(&refused)?,
                Err(Failure::Denied(token)) if refused.is_empty() => refused = token,
                Err(failure) => return Err(tell(failure)),
            }
        }
    }
}

#[cfg(feature = "process")]
impl Server {
    /// The program, started and greeted if this is the first use of it.
    fn running(&self, program: &Program) -> Result<Arc<crate::process::Process>, String> {
        let mut running = program.running.lock().unwrap();
        if let Some(process) = &*running {
            return Ok(process.clone());
        }
        let process = Arc::new(crate::process::Process::start(&program.name, &program.args, &program.variables)?);
        let answer = self.exchange(&process, "initialize", greeting())?;
        *self.mode.lock().unwrap() = if answer.get("result").is_some() {
            process.tell(&Json::object(vec![
                ("jsonrpc", Json::str("2.0")),
                ("method", Json::str("notifications/initialized")),
            ]))?;
            Mode::Legacy(String::new())
        } else {
            Mode::Modern
        };
        *running = Some(process.clone());
        Ok(process)
    }

    fn exchange(&self, process: &crate::process::Process, method: &str, params: Json) -> Result<Json, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let message = Json::object(vec![
            ("jsonrpc", Json::str("2.0")),
            ("id", Json::Int(id)),
            ("method", Json::str(method)),
            ("params", params),
        ]);
        process.ask(id, &message, self.longest)
    }

    fn ask_program(&self, program: &Program, method: &str, params: Json) -> Result<Json, String> {
        let process = self.running(program)?;
        let mut params = params;
        if *self.mode.lock().unwrap() == Mode::Modern {
            add_meta(&mut params);
        }
        let answer = self.exchange(&process, method, params)?;
        match answer.get("result") {
            Some(result) => Ok(result.clone()),
            None => {
                let why = answer.at("error.message").and_then(|text| text.as_str()).unwrap_or("no reason given");
                Err(format!("the MCP server says: {}", why))
            }
        }
    }
}

/// Who we are.
fn client_info() -> Json {
    Json::object(vec![("name", Json::str("cabasa")), ("version", Json::str(env!("CARGO_PKG_VERSION")))])
}

/// What opens a session of the older protocol.
fn greeting() -> Json {
    Json::object(vec![
        ("protocolVersion", Json::str(LEGACY)),
        ("capabilities", Json::Object(Vec::new())),
        ("clientInfo", client_info()),
    ])
}

/// What each request of the newer protocol says about us.
fn add_meta(params: &mut Json) {
    let extension = vec![("io.modelcontextprotocol/oauth-client-credentials", Json::Object(Vec::new()))];
    let capabilities = Json::object(vec![("extensions", Json::object(extension))]);
    params.set(
        "_meta",
        Json::object(vec![
            ("io.modelcontextprotocol/protocolVersion", Json::str(MODERN)),
            ("io.modelcontextprotocol/clientInfo", client_info()),
            ("io.modelcontextprotocol/clientCapabilities", capabilities),
        ]),
    );
}

fn tell(failure: Failure) -> String {
    match failure {
        Failure::Old => "the MCP server refused the protocol".to_string(),
        Failure::Expired => "the MCP server ended the session".to_string(),
        Failure::Denied(_) => "the MCP server refused the token".to_string(),
        Failure::Other(why) => why,
    }
}

/// The text of a tool's result, or its error.
fn result_text(result: &Json) -> Result<String, String> {
    if result.text("resultType") == "input_required" {
        return Err("the server wants more input from a person, which Cabasa can't give".to_string());
    }
    let mut text = String::new();
    if let Some(blocks) = result.get("content").and_then(|blocks| blocks.as_array()) {
        for block in blocks.iter() {
            if !text.is_empty() {
                text.push('\n');
            }
            match block.text("type") {
                "text" => text.push_str(block.text("text")),
                "resource" if !block.at("resource.text").is_none() => {
                    text.push_str(block.at("resource.text").and_then(|text| text.as_str()).unwrap_or(""));
                }
                kind => text.push_str(&format!("[{} left out]", kind)),
            }
        }
    }
    if text.is_empty() {
        if let Some(data) = result.get("structuredContent") {
            text = data.to_string();
        }
    }
    if result.get("isError") == Some(&Json::Bool(true)) { Err(text) } else { Ok(text) }
}

impl Mcp {
    /// A server at this address.
    pub fn new(url: &str) -> Mcp {
        Mcp {
            server: Server {
                client: Client::new(),
                url: url.to_string(),
                headers: Vec::new(),
                access: None,
                mode: Mutex::new(Mode::Unknown),
                next_id: AtomicI64::new(1),
                #[cfg(feature = "process")]
                program: None,
                #[cfg(feature = "process")]
                longest: std::time::Duration::from_secs(300),
            },
            prefix: String::new(),
            only: Vec::new(),
            reads: Vec::new(),
            pin: String::new(),
        }
    }

    /// A server that is a program on this machine, such as
    /// `Mcp::program("npx", &["-y", "@modelcontextprotocol/server-filesystem", "."])`.
    ///
    /// It runs until the last of its tools is gone. It can do whatever you can, since only its calls go through the
    /// policy. Of your environment it gets `PATH`, `HOME` and the like, and what `variable` adds.
    #[cfg(feature = "process")]
    pub fn program(name: &str, args: &[&str]) -> Mcp {
        let mut made = Mcp::new("");
        let args = args.iter().map(|arg| arg.to_string()).collect();
        made.server.program =
            Some(Program { name: name.to_string(), args: args, variables: Vec::new(), running: Mutex::new(None) });
        made
    }

    /// Sets a variable of the program's environment, such as a token that it needs.
    #[cfg(feature = "process")]
    pub fn variable(mut self, name: &str, value: &str) -> Mcp {
        if let Some(program) = &mut self.server.program {
            program.variables.push((name.to_string(), value.to_string()));
        }
        self
    }

    /// How long a program may take for one answer, 300 seconds unless you set this. For a server over HTTP, set
    /// the timeouts of its `client`.
    #[cfg(feature = "process")]
    pub fn longest(mut self, time: std::time::Duration) -> Mcp {
        self.server.longest = time;
        self
    }

    /// Adds a header to each request, such as `Authorization`.
    pub fn header(mut self, name: &str, value: &str) -> Mcp {
        self.server.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// Asks this for a token before each request, such as one from your store of secrets.
    pub fn token<F: Fn() -> Result<String, String> + Send + Sync + 'static>(mut self, function: F) -> Mcp {
        self.server.access = Some(Access::function(Arc::new(function)));
        self
    }

    /// Uses the sign-in of the person who ran `cabasa login <url>`, and renews it when it ends.
    pub fn signed_in(mut self) -> Mcp {
        self.server.access = Some(Access::login());
        self
    }

    /// Signs in as this program, with no person beside it. The secret goes to `issuer` and nowhere else. `scope` can be
    /// empty.
    pub fn machine(mut self, issuer: &str, client_id: &str, secret: &str, scope: &str) -> Mcp {
        self.server.access = Some(Access::machine(issuer, client_id, secret, scope));
        self
    }

    /// Replaces the HTTP client, as for other timeouts.
    pub fn client(mut self, client: Client) -> Mcp {
        self.server.client = client;
        self
    }

    /// Puts this and `_` before each tool's name, to keep servers apart.
    pub fn prefix(mut self, prefix: &str) -> Mcp {
        self.prefix = format!("{}_", prefix);
        self
    }

    /// Takes these tools and no others, by the server's names for them.
    pub fn only(mut self, tools: &[&str]) -> Mcp {
        for tool in tools.iter() {
            self.only.push(tool.to_string());
        }
        self
    }

    /// Says that these tools change nothing, so they run without asking and in parallel.
    pub fn reads(mut self, tools: &[&str]) -> Mcp {
        for tool in tools.iter() {
            self.reads.push(tool.to_string());
        }
        self
    }

    /// Accepts the tools only if their names, descriptions and schemas are as they were when someone looked at
    /// them. An error tells the present fingerprint.
    pub fn pinned(mut self, fingerprint: &str) -> Mcp {
        self.pin = fingerprint.to_string();
        self
    }

    /// Asks the server for its tools.
    pub fn tools(self) -> Result<Vec<Tool>, String> {
        let mut found: Vec<Json> = Vec::new();
        let mut params = Json::Object(Vec::new());
        for _ in 0..100 {
            let page = self.server.ask("tools/list", params, &[])?;
            if let Some(tools) = page.get("tools").and_then(|tools| tools.as_array()) {
                found.extend_from_slice(tools);
            }
            params = match page.get("nextCursor") {
                Some(Json::Str(cursor)) => Json::object(vec![("cursor", Json::str(cursor))]),
                _ => break,
            };
        }
        found.retain(|tool| self.only.is_empty() || self.only.iter().any(|name| name.as_str() == tool.text("name")));
        for name in self.only.iter() {
            if !found.iter().any(|tool| tool.text("name") == name.as_str()) {
                return Err(format!("the MCP server has no tool `{}`", name));
            }
        }
        found.sort_by(|a, b| a.text("name").cmp(b.text("name")));
        if !self.pin.is_empty() {
            let mut all = String::new();
            for tool in found.iter() {
                let schema = tool.get("inputSchema").cloned().unwrap_or(Json::Null);
                let parts = vec![Json::str(tool.text("name")), Json::str(tool.text("description")), schema];
                Json::Array(parts).write(&mut all);
            }
            let present = hex(&sha256(&[all.as_bytes()]));
            if present != self.pin {
                return Err(format!("the MCP server's tools aren't the pinned ones: they are now {}", present));
            }
        }

        let server = Arc::new(self.server);
        let mut tools = Vec::new();
        for tool in found.iter() {
            let name = tool.text("name").to_string();
            let schema = tool.get("inputSchema").cloned().unwrap_or(Json::object(vec![("type", Json::str("object"))]));
            // The protocol says to leave out a tool whose headers are wrong, and keep the others.
            let mirrored = match mirrored(&schema) {
                Ok(mirrored) => mirrored,
                Err(_) => continue,
            };
            // Models take fewer characters in a name than MCP does.
            let mut plain = self.prefix.clone();
            for c in name.chars() {
                plain.push(if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' });
            }
            let made = if self.reads.contains(&name) {
                Tool::read(&plain, tool.text("description"))
            } else {
                Tool::write(&plain, tool.text("description"))
            };
            let server = server.clone();
            tools.push(made.schema(schema).runs(move |input| {
                let mut extra = Vec::new();
                for (path, header) in mirrored.iter() {
                    let mut value = Some(input);
                    for part in path.split('\n') {
                        value = value.and_then(|value| value.get(part));
                    }
                    let text = match value {
                        None | Some(Json::Null) => continue,
                        Some(Json::Str(text)) => text.clone(),
                        Some(other) => other.to_string(),
                    };
                    extra.push((format!("Mcp-Param-{}", header), header_value(&text)));
                }
                let params = Json::object(vec![("name", Json::str(&name)), ("arguments", input.clone())]);
                result_text(&server.ask("tools/call", params, &extra)?)
            }));
        }
        Ok(tools)
    }
}
