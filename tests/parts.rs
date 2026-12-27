//! The parts that take text from outside.

use cabasa::json::Json;
use cabasa::policy::matches_pattern;
use cabasa::{Effect, Policy, files, schema, sha256};

#[test]
fn json_takes_what_is_json_and_nothing_else() {
    for good in [
        "null",
        "true",
        "-0",
        "[1,2.5,-3e2]",
        r#"{"a":{"b":[]}}"#,
        r#""\u00e9\ud83d\ude00\n""#,
        " [ ] ",
        "9223372036854775807",
    ] {
        let value = Json::parse(good).unwrap_or_else(|error| panic!("{}: {}", good, error));
        assert_eq!(Json::parse(&value.to_string()).unwrap(), value, "{}", good);
    }
    for bad in [
        "",
        "nul",
        "01",
        "1.",
        "+1",
        ".5",
        "1e",
        "[1,]",
        "[1 2]",
        "{\"a\":1,}",
        "{a:1}",
        "\"\n\"",
        r#""\x""#,
        r#""\ud800""#,
        "\"",
        "[",
        "1 2",
        "'a'",
        "NaN",
        r#"{"a":1,"a":2}"#,
        "\u{feff}1",
        "1e999",
    ] {
        assert!(Json::parse(bad).is_err(), "{}", bad);
    }
    assert!(Json::parse(&"[".repeat(100_000)).is_err());
    assert_eq!(Json::parse(r#""\ud83d\ude00""#).unwrap().as_str(), Some("😀"));
}

/// Bent and cut text must give an error, never a panic.
#[test]
fn json_survives_noise() {
    let seed = r#"{"a":[1,-2.5e3,true,null,"x\u00e9\n"],"b":{"c":"é😀"}}"#;
    let mut state: u64 = 7;
    for _ in 0..200_000 {
        let mut bytes = seed.as_bytes().to_vec();
        for _ in 0..3 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let at = (state >> 33) as usize % bytes.len();
            match state >> 62 {
                0 => bytes[at] = (state >> 20) as u8,
                1 => bytes.truncate(at.max(1)),
                2 => bytes.insert(at, b"\"\\{}[],:"[(state >> 25) as usize % 8]),
                _ => {
                    bytes.remove(at);
                    bytes.push(b' ');
                }
            }
        }
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if let Ok(value) = Json::parse(text) {
                assert_eq!(Json::parse(&value.to_string()).unwrap(), value);
            }
        }
    }
}

#[test]
fn sha256_and_hmac_fit_the_published_vectors() {
    let hash = |text: &str| sha256::hex(&sha256::sha256(&[text.as_bytes()]));
    assert_eq!(hash(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(hash("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(
        hash("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(hash(&"a".repeat(1_000_000)), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    // RFC 4231, cases 2 and 6.
    assert_eq!(
        sha256::hex(&sha256::hmac(b"Jefe", &[b"what do ya want ", b"for nothing?"])),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
    assert_eq!(
        sha256::hex(&sha256::hmac(&[0xaa; 131], &[b"Test Using Larger Than Block-Size Key - Hash Key First"])),
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
    );
}

#[test]
fn schemas_check_inputs() {
    let schema = Json::parse(
        r#"{"type":"object","required":["to"],"additionalProperties":false,"properties":{
            "to":{"type":"string","minLength":1},"n":{"type":["integer","null"],"minimum":1,"maximum":5},
            "tags":{"type":"array","items":{"enum":["a","b"]},"maxItems":2}}}"#,
    )
    .unwrap();
    let fits = |text: &str| schema::check(&schema, &Json::parse(text).unwrap());
    assert!(fits(r#"{"to":"x","n":5,"tags":["a","b"]}"#).is_ok());
    assert!(fits(r#"{"to":"x","n":null}"#).is_ok());
    for bad in [
        "{}",
        "[]",
        r#"{"to":""}"#,
        r#"{"to":1}"#,
        r#"{"to":"x","n":6}"#,
        r#"{"to":"x","n":0}"#,
        r#"{"to":"x","n":1.5}"#,
        r#"{"to":"x","tags":["c"]}"#,
        r#"{"to":"x","tags":["a","a","a"]}"#,
        r#"{"to":"x","more":1}"#,
    ] {
        assert!(fits(bad).is_err(), "{}", bad);
    }
}

#[test]
fn patterns() {
    for (pattern, text, fits) in [
        ("*", "", true),
        ("crm_*", "crm_read", true),
        ("crm_*", "xcrm_read", false),
        ("*_read", "crm_read", true),
        ("a*b*c", "aXbYc", true),
        ("a*b*c", "aXcYb", false),
        ("read", "reads", false),
        ("a*a", "a", false),
        ("", "", true),
    ] {
        assert_eq!(matches_pattern(pattern, text), fits, "{} {}", pattern, text);
    }
}

#[test]
fn policies() {
    let policy = Policy::parse(include_str!("../policies/support.json")).unwrap();
    let decide =
        |tool: &str, effect: Effect, input: &str| policy.decide(tool, effect, &Json::parse(input).unwrap(), 0).verdict;
    assert_eq!(decide("crm_lookup", Effect::Read, "{}"), "allow");
    assert_eq!(decide("refund", Effect::Write, r#"{"dollars":20}"#), "allow");
    assert_eq!(decide("refund", Effect::Write, r#"{"dollars":50}"#), "allow");
    assert_eq!(decide("refund", Effect::Write, r#"{"dollars":51}"#), "ask");
    assert_eq!(decide("refund", Effect::Write, r#"{"dollars":501}"#), "deny");
    // What the test can't read must not slip past the rule that forbids.
    assert_ne!(decide("refund", Effect::Write, r#"{"dollars":"20"}"#), "allow");
    assert_ne!(decide("refund", Effect::Write, "{}"), "allow");
    assert_eq!(decide("write_file", Effect::Write, r#"{"path":"drafts/a.md"}"#), "allow");
    assert_eq!(decide("write_file", Effect::Write, r#"{"path":"drafts/../secret"}"#), "ask");
    assert_eq!(decide("write_file", Effect::Write, r#"{"path":"draftsy/a"}"#), "ask");
    assert_eq!(decide("drop_table", Effect::Destructive, "{}"), "deny");
    assert_eq!(policy.decide("refund", Effect::Write, &Json::parse(r#"{"dollars":1}"#).unwrap(), 3).verdict, "deny");

    for typo in [
        r#"{"rule":[]}"#,
        r#"{"defaults":{"writes":"deny"}}"#,
        r#"{"defaults":{"write":"never"}}"#,
        r#"{"rules":[{"tool":"a","then":"deny"}]}"#,
        r#"{"rules":[{"tools":"a"}]}"#,
        r#"{"rules":[{"tools":"a","when":{"x":{"atmost":1}},"then":"allow"}]}"#,
        r#"{"max_calls":{"a":-1}}"#,
    ] {
        assert!(Policy::parse(typo).is_err(), "{}", typo);
    }
}

// Windows lets only some users make links.
#[cfg(unix)]
#[test]
fn file_tools_stay_in_their_folder() {
    let top = std::env::temp_dir().join(format!("cabasa-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    std::fs::create_dir_all(top.join("in/sub")).unwrap();
    std::fs::write(top.join("secret"), "secret").unwrap();
    std::fs::write(top.join("in/a.txt"), "hello").unwrap();
    std::os::unix::fs::symlink(&top, top.join("in/out")).unwrap();
    std::os::unix::fs::symlink(top.join("gone"), top.join("in/dangling")).unwrap();

    use cabasa::{Agent, Script};
    let calls = |name: &str, path: &str| {
        let tools = files::tools(top.join("in").to_str().unwrap()).unwrap();
        let input = Json::object(vec![("path", Json::str(path)), ("content", Json::str("new"))]);
        let input = if name == "write_file" { input } else { Json::object(vec![("path", Json::str(path))]) };
        let model = std::sync::Arc::new(Script::new().calls(&[("a", name, &input.to_string())]).says("."));
        let agent = Agent::with(model.clone()).tools(tools).policy(Policy::new().allow("*")).build().unwrap();
        agent.run("Go").unwrap();
        match &model.seen()[1].last().unwrap().blocks[0] {
            cabasa::model::Block::Answer { content, is_error, .. } => {
                if *is_error {
                    Err(content.clone())
                } else {
                    Ok(content.clone())
                }
            }
            _ => panic!(),
        }
    };
    assert_eq!(calls("read_file", "a.txt").unwrap(), "hello");
    assert_eq!(calls("read_file", "sub/../a.txt").unwrap(), "hello");
    assert_eq!(calls("list_files", ".").unwrap(), "a.txt\ndangling\nout/\nsub/");
    assert!(calls("write_file", "sub/new.txt").is_ok());
    for bad in ["../secret", "out/secret", "/etc/passwd", "sub/../../secret"] {
        assert!(calls("read_file", bad).is_err(), "{}", bad);
    }
    for bad in ["../new", "out/new", "dangling", "/tmp/new", ".."] {
        assert!(calls("write_file", bad).is_err(), "{}", bad);
    }
    assert!(!top.join("new").exists() && !top.join("gone").exists());
}

/// Runs one file tool, and gives its answer with whether it is an error.
fn use_file_tool(folder: &str, name: &str, input: &str) -> (String, bool) {
    let model = std::sync::Arc::new(cabasa::Script::new().calls(&[("a", name, input)]).says("."));
    let agent = cabasa::Agent::with(model.clone())
        .tools(files::tools(folder).unwrap())
        .policy(Policy::new().allow("*"))
        .build()
        .unwrap();
    agent.run("Go").unwrap();
    match &model.seen()[1].last().unwrap().blocks[0] {
        cabasa::model::Block::Answer { content, is_error, .. } => (content.clone(), *is_error),
        _ => panic!(),
    }
}

#[test]
fn files_are_searched_and_edited() {
    let top = std::env::temp_dir().join(format!("cabasa-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    std::fs::create_dir_all(top.join("in/sub")).unwrap();
    std::fs::create_dir_all(top.join("in/.git")).unwrap();
    std::fs::write(top.join("secret"), "kettle").unwrap();
    std::fs::write(top.join("in/a.txt"), "one\nkettle\ntwo two\n").unwrap();
    std::fs::write(top.join("in/sub/b.txt"), "a kettle").unwrap();
    std::fs::write(top.join("in/.git/c"), "kettle").unwrap();
    std::fs::write(top.join("in/binary"), [0xff, 0xfe, b'k']).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&top, top.join("in/out")).unwrap();
    let folder = top.join("in").to_str().unwrap().to_string();
    let go = |name: &str, input: &str| use_file_tool(&folder, name, input);

    let found = go("find_text", r#"{"text":"kettle","path":"."}"#);
    assert_eq!(found, ("a.txt:2: kettle\nsub/b.txt:1: a kettle".to_string(), false));
    assert_eq!(go("find_text", r#"{"text":"two","path":"a.txt"}"#).0, "a.txt:3: two two");
    assert_eq!(go("find_text", r#"{"text":"pan","path":"sub"}"#).0, "nothing found");
    assert!(go("find_text", r#"{"text":"kettle","path":"out"}"#).1);
    assert_eq!(go("read_file", r#"{"path":"a.txt","from":2,"lines":1}"#).0, "kettle");

    assert!(go("edit_file", r#"{"path":"a.txt","old":"two","new":"2"}"#).0.contains("2 times"));
    assert!(go("edit_file", r#"{"path":"a.txt","old":"six","new":"6"}"#).1);
    assert!(go("edit_file", r#"{"path":"a.txt","old":"","new":"6"}"#).1);
    assert!(go("edit_file", r#"{"path":"out/secret","old":"kettle","new":"6"}"#).1);
    assert!(!go("edit_file", r#"{"path":"a.txt","old":"two two","new":"$1 2"}"#).1);
    assert_eq!(std::fs::read_to_string(top.join("in/a.txt")).unwrap(), "one\nkettle\n$1 2\n");
    assert_eq!(files::reading(&folder).unwrap().len(), 3);
}
