//! The record of a run: one JSON object for each step, each with a hash of all before it.
//!
//! A run's state is computed from its journal and nothing else. So a run can stop at any step, also by a crash,
//! and go on later in another process.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};

use crate::json::Json;
use crate::sha256::{hex, hmac, sha256};

/// One step of a run.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub number: u64,
    /// Milliseconds since 1970.
    pub time: u64,
    /// What happened. docs/architecture.md lists the kinds.
    pub kind: String,
    pub data: Json,
    /// Of this record and all before it.
    pub hash: String,
}

/// Where the first record's hash starts from.
const START: &str = "cabasa-journal-1";

/// Where a run is recorded.
pub struct Journal {
    file: Option<File>,
    /// Kept open for its lock.
    _lock: Option<File>,
    path: String,
    key: Vec<u8>,
    records: Vec<Record>,
}

pub(crate) fn now() -> u64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => since.as_millis() as u64,
        Err(_) => 0,
    }
}

fn digest(key: &[u8], before: &str, body: &str) -> String {
    let parts = [before.as_bytes(), b"\n", body.as_bytes()];
    if key.is_empty() { hex(&sha256(&parts)) } else { hex(&hmac(key, &parts)) }
}

fn body(number: u64, time: u64, kind: &str, data: &Json) -> String {
    let mut out = format!("\"number\":{},\"time\":{},\"kind\":", number, time);
    crate::json::write_str(kind, &mut out);
    out.push_str(",\"data\":");
    data.write(&mut out);
    out
}

impl Journal {
    /// Keeps the records in memory only, so the run can't outlive its process.
    pub fn in_memory() -> Journal {
        Journal { file: None, _lock: None, path: String::new(), key: Vec::new(), records: Vec::new() }
    }

    /// Starts a file, which mustn't exist yet. It makes the file's folder if there is none.
    pub fn create(path: &str) -> Result<Journal, String> {
        Journal::create_keyed(path, "")
    }

    /// Uses a secret key for the hashes. Without a key, anyone who can write the file can also make new hashes.
    pub fn create_keyed(path: &str, key: &str) -> Result<Journal, String> {
        if let Some(folder) = std::path::Path::new(path).parent().filter(|folder| !folder.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder).map_err(|error| format!("can't make {}: {}", folder.display(), error))?;
        }
        let file = OpenOptions::new()
            .append(true)
            .read(true)
            .create_new(true)
            .open(path)
            .map_err(|error| format!("can't create {}: {}", path, error))?;
        let lock = crate::lock::take(&file, path)?;
        sync_folder(path)?;
        let (path, key) = (path.to_string(), key.as_bytes().to_vec());
        Ok(Journal { file: Some(file), _lock: lock, path: path, key: key, records: Vec::new() })
    }

    /// Opens the file if there is one, and else starts it.
    pub fn at(path: &str) -> Result<Journal, String> {
        if std::path::Path::new(path).exists() { Journal::open(path) } else { Journal::create(path) }
    }

    /// Opens a file to go on with it. `open_keyed` says more.
    pub fn open(path: &str) -> Result<Journal, String> {
        Journal::open_keyed(path, "")
    }

    /// Opens a file to go on with it, and checks every hash. Only one process can have it open.
    ///
    /// A crash can leave half a record at the end. That is cut off, since no step is taken before its record is whole.
    pub fn open_keyed(path: &str, key: &str) -> Result<Journal, String> {
        let mut file = OpenOptions::new()
            .append(true)
            .read(true)
            .open(path)
            .map_err(|error| format!("can't open {}: {}", path, error))?;
        let lock = crate::lock::take(&file, path)?;
        let (records, whole, is_cut) = load(&mut file, path, key)?;
        if is_cut {
            // Windows wants more than the right to append for this, so it takes another handle.
            let whole_file = OpenOptions::new().write(true).open(path);
            let whole_file = whole_file.map_err(|error| format!("can't mend {}: {}", path, error))?;
            whole_file.set_len(whole).map_err(|error| format!("can't mend {}: {}", path, error))?;
            whole_file.sync_data().map_err(|error| format!("can't mend {}: {}", path, error))?;
        }
        let (path, key) = (path.to_string(), key.as_bytes().to_vec());
        Ok(Journal { file: Some(file), _lock: lock, path: path, key: key, records: records })
    }

    /// Reads and checks a file without locking or changing it.
    pub fn read(path: &str, key: &str) -> Result<Vec<Record>, String> {
        let mut file = File::open(path).map_err(|error| format!("can't open {}: {}", path, error))?;
        Ok(load(&mut file, path, key)?.0)
    }

    /// A new journal beside this one, with the same key. It is in memory if this one is.
    pub(crate) fn beside(&self, name: &str) -> Result<Journal, String> {
        if self.file.is_none() {
            return Ok(Journal::in_memory());
        }
        let stem = self.path.strip_suffix(".jsonl").unwrap_or(&self.path);
        let mut journal = Journal::create(&format!("{}.{}.jsonl", stem, name))?;
        journal.key = self.key.clone();
        Ok(journal)
    }

    /// All steps so far.
    pub fn records(&self) -> &Vec<Record> {
        &self.records
    }

    /// Empty for a journal in memory.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The hash of the last record, which stands for the whole journal.
    pub fn head(&self) -> String {
        match self.records.last() {
            Some(record) => record.hash.clone(),
            None => START.to_string(),
        }
    }

    pub(crate) fn append(&mut self, kind: &str, data: Json, is_durable: bool) -> Result<(), String> {
        let number = self.records.len() as u64;
        let time = now();
        let body = body(number, time, kind, &data);
        let hash = digest(&self.key, &self.head(), &body);
        if let Some(file) = &mut self.file {
            let line = format!("{{{},\"hash\":\"{}\"}}\n", body, hash);
            file.write_all(line.as_bytes()).map_err(|error| format!("can't write {}: {}", self.path, error))?;
            if is_durable {
                file.sync_data().map_err(|error| format!("can't write {}: {}", self.path, error))?;
            }
        }
        self.records.push(Record { number: number, time: time, kind: kind.to_string(), data: data, hash: hash });
        Ok(())
    }
}

/// Whether this is between the parts of a path.
fn is_slash(c: char) -> bool {
    c == '/' || cfg!(windows) && c == '\\'
}

/// Where a sub-agent's journal is now, which is beside its caller's, also if both were moved.
pub fn beside_of(path: &str, child: &str) -> String {
    let folder = path.rfind(is_slash).map(|at| &path[..at + 1]).unwrap_or("");
    format!("{}{}", folder, child.rsplit(is_slash).next().unwrap_or(""))
}

/// Makes a new file's name durable too.
fn sync_folder(path: &str) -> Result<(), String> {
    if cfg!(windows) {
        // It can't open folders, and writes names to its own journal.
        return Ok(());
    }
    let folder = match path.rfind(is_slash) {
        Some(0) => "/",
        Some(at) => &path[..at],
        None => ".",
    };
    let folder = File::open(folder).map_err(|error| format!("can't open {}: {}", folder, error))?;
    folder.sync_all().map_err(|error| format!("can't sync the folder of {}: {}", path, error))
}

/// Gives the records, the length of the whole ones, and whether something is left after them.
fn load(file: &mut File, path: &str, key: &str) -> Result<(Vec<Record>, u64, bool), String> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| format!("can't read {}: {}", path, error))?;
    let whole = match bytes.iter().rposition(|&byte| byte == b'\n') {
        Some(at) => at + 1,
        None => 0,
    };
    let is_cut = whole < bytes.len();
    bytes.truncate(whole);
    let text = String::from_utf8(bytes).map_err(|_| format!("{} isn't text", path))?;
    let mut records: Vec<Record> = Vec::new();
    let mut before = START.to_string();
    for line in text.lines() {
        let number = records.len() as u64;
        let broken = || format!("{}: record {} doesn't fit its hash, so the file was changed", path, number);
        // The hash is of the text as written, so nothing depends on how JSON is printed again.
        let at = line.rfind(",\"hash\":\"").ok_or(broken())?;
        let hash = line[at + 9..].strip_suffix("\"}").ok_or(broken())?;
        let inner = line[..at].strip_prefix('{').ok_or(broken())?;
        if digest(key.as_bytes(), &before, inner).as_str() != hash {
            return Err(broken());
        }
        let json = Json::parse(line).map_err(|_| broken())?;
        if json.get("number").and_then(|n| n.as_u64()) != Some(number) {
            return Err(broken());
        }
        records.push(Record {
            number: number,
            time: json.count("time"),
            kind: json.text("kind").to_string(),
            data: json.get("data").cloned().unwrap_or(Json::Null),
            hash: hash.to_string(),
        });
        before = hash.to_string();
    }
    Ok((records, whole as u64, is_cut))
}
