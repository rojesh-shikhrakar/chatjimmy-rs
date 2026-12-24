use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use chatjimmy::{ChatRequest, Client, Stats};
use futures::StreamExt;
use serde_json::{json, Map, Value};

use crate::Defaults;

/// A line is a request if it is a JSON object with a `prompt` key; otherwise it is a plain prompt.
/// Returns the request and its optional `id` (a string or number, echoed unchanged). `Err` carries
/// the `id` when one could be read, plus the message for the error record.
pub fn parse_line(
    line: &str,
    d: &Defaults,
) -> Result<(ChatRequest, Option<Value>), (Option<Value>, String)> {
    let line = line.trim_end_matches('\r');
    let obj = match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(o)) if o.contains_key("prompt") => o,
        _ => return Ok((d.request(line), None)),
    };
    let id = match obj.get("id") {
        None => None,
        Some(v @ (Value::String(_) | Value::Number(_))) => Some(v.clone()),
        Some(_) => return Err((None, "`id` must be a string or number".into())),
    };
    match request_from(&obj, d) {
        Ok(req) => Ok((req, id)),
        Err(msg) => Err((id, msg)),
    }
}

const KNOWN_KEYS: [&str; 5] = ["prompt", "id", "model", "system_prompt", "top_k"];

fn request_from(obj: &Map<String, Value>, d: &Defaults) -> Result<ChatRequest, String> {
    let str_field = |key: &str| -> Result<Option<String>, String> {
        match obj.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("`{key}` must be a string")),
        }
    };
    for key in obj.keys().filter(|k| !KNOWN_KEYS.contains(&k.as_str())) {
        eprintln!("chatjimmy: warning: ignoring unknown key `{key}` in batch request");
    }
    let prompt = str_field("prompt")?.expect("key checked by caller");
    let mut req = d.request(&prompt);
    if let Some(v) = obj.get("top_k") {
        let top_k = v.as_u64().and_then(|n| u32::try_from(n).ok());
        req = req.top_k(top_k.ok_or("`top_k` must be a non-negative integer")?);
    }
    if let Some(model) = str_field("model")? {
        req = req.model(&model);
    }
    if let Some(system) = str_field("system_prompt")? {
        req = req.system_prompt(&system);
    }
    Ok(req)
}

/// One JSONL output line.
pub enum Record {
    Ok { index: usize, id: Option<Value>, text: String, stats: Option<Stats> },
    Err { index: usize, id: Option<Value>, error: String },
}

impl Record {
    pub fn to_line(&self) -> String {
        let mut m = Map::new();
        let (index, id) = match self {
            Record::Ok { index, id, .. } | Record::Err { index, id, .. } => (index, id),
        };
        m.insert("index".into(), json!(index));
        if let Some(id) = id {
            m.insert("id".into(), id.clone());
        }
        match self {
            Record::Ok { text, stats, .. } => {
                m.insert("ok".into(), json!(true));
                m.insert("text".into(), json!(text));
                m.insert("stats".into(), json!(stats));
            }
            Record::Err { error, .. } => {
                m.insert("ok".into(), json!(false));
                m.insert("error".into(), json!(error));
            }
        }
        Value::Object(m).to_string()
    }
}

fn write_record(out: &mut impl Write, rec: &Record) -> std::io::Result<()> {
    writeln!(out, "{}", rec.to_line())?;
    out.flush()
}

/// Opens the `--resume` file for appending, first dropping its failed and cut-off records.
/// Returns it with the indices that already succeeded. On error the file is left as it was.
pub fn resume(path: &Path, lines: &[String]) -> Result<(HashSet<usize>, File), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = OpenOptions::new().read(true).append(true).create(true).open(path).map_err(fail)?;
    if !file.metadata().map_err(fail)?.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    let mut old = Vec::new();
    file.read_to_end(&mut old).map_err(fail)?;
    let ids: Vec<_> = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| line_id(l)).collect();
    let (done, kept) = successes(&old, &ids).map_err(|e| format!("{}: {e}", path.display()))?;
    if !old.is_empty() {
        let (n, left) = (done.len(), ids.len() - done.len());
        eprintln!("chatjimmy: resuming {}: {n} done, {left} remaining", path.display());
    }
    if kept != old {
        file = replace(path, &kept).map_err(fail)?;
    }
    Ok((done, file))
}

/// Picks the successful records out of a results file: their indices, and their lines unchanged.
/// `ids` holds the `id` of each input line.
fn successes(old: &[u8], ids: &[Option<Value>]) -> Result<(HashSet<usize>, Vec<u8>), String> {
    const START: &[u8] = b"{\"index\":"; // how every record begins
    let (mut done, mut kept) = (HashSet::new(), Vec::new());
    for (n, line) in old.split_inclusive(|&b| b == b'\n').enumerate() {
        let rec: Value = match serde_json::from_slice(line) {
            Ok(rec) => rec,
            // Only the last line can lack a newline: a record cut off by an interruption.
            Err(_) if !line.ends_with(b"\n") && (line.starts_with(START) || START.starts_with(line)) => break,
            Err(_) => Value::Null,
        };
        let (index, ok) = match (rec["index"].as_u64(), &rec["ok"], &rec["text"], &rec["error"]) {
            (Some(i), Value::Bool(true), Value::String(_), _) => (i as usize, true),
            (Some(i), Value::Bool(false), _, Value::String(_)) => (i as usize, false),
            _ => return Err(format!("line {} is not a batch record; is this the right file?", n + 1)),
        };
        if !ok {
            continue;
        }
        // Re-read the input's id as the record's was: float parsing can be off by one bit.
        let id = ids.get(index).map(|id| id.as_ref().and_then(|v| serde_json::from_str(&v.to_string()).ok()));
        if id != Some(rec.get("id").cloned()) {
            return Err(format!("line {} (index {index}) doesn't match the input; has the input changed?", n + 1));
        }
        if done.insert(index) {
            kept.extend_from_slice(line.strip_suffix(b"\n").unwrap_or(line));
            kept.push(b'\n');
        }
    }
    Ok((done, kept))
}

/// Atomically replaces the contents of `path`, keeping its permissions and any symlink to it.
/// Returns the new file, open for appending.
fn replace(path: &Path, data: &[u8]) -> std::io::Result<File> {
    let path = path.canonicalize()?;
    let mut tmp = path.clone().into_os_string();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let mut file = OpenOptions::new().append(true).create_new(true).open(&tmp)?;
    let written = (|| {
        file.set_permissions(path.metadata()?.permissions())?;
        file.write_all(data)?;
        file.sync_all()?;
        std::fs::rename(&tmp, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| file)
}

/// The `id` that `parse_line` would echo for this line.
fn line_id(line: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(line).ok()?;
    v.get("prompt")?;
    v.get("id").filter(|id| id.is_string() || id.is_number()).cloned()
}

/// Runs every non-blank line as a request and writes one record per line as results arrive.
/// Lines whose index is in `done` are skipped.
/// Returns whether every request succeeded. Write errors (e.g. a closed pipe) are returned.
pub async fn run_batch(
    client: &Client,
    lines: impl IntoIterator<Item = String>,
    d: &Defaults,
    concurrency: usize,
    done: &HashSet<usize>,
    out: &mut impl Write,
) -> std::io::Result<bool> {
    let mut all_ok = true;
    let mut reqs = Vec::new();
    let mut meta: Vec<(usize, Option<Value>)> = Vec::new(); // submission index -> (line index, id)
    let lines = lines.into_iter().filter(|l| !l.trim().is_empty()).enumerate();
    for (index, line) in lines.filter(|(i, _)| !done.contains(i)) {
        match parse_line(&line, d) {
            Ok((req, id)) => {
                reqs.push(req);
                meta.push((index, id));
            }
            Err((id, error)) => {
                all_ok = false;
                write_record(out, &Record::Err { index, id, error })?;
            }
        }
    }
    let mut results = std::pin::pin!(client.chat_many_stream(reqs, concurrency));
    while let Some((k, res)) = results.next().await {
        let (index, id) = meta[k].clone();
        let rec = match res {
            Ok(r) => Record::Ok { index, id, text: r.text, stats: r.stats },
            Err(e) => {
                all_ok = false;
                Record::Err { index, id, error: e.to_string() }
            }
        };
        write_record(out, &rec)?;
    }
    Ok(all_ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn d() -> Defaults {
        Defaults { model: "dm".into(), system_prompt: "ds".into(), top_k: 8 }
    }

    fn prompt(r: &chatjimmy::ChatRequest) -> &str {
        &r.messages[0].content
    }

    #[test]
    fn plain_line_uses_defaults() {
        let (r, id) = parse_line("hello", &d()).unwrap();
        assert_eq!(prompt(&r), "hello");
        assert_eq!((r.model.as_str(), r.system_prompt.as_str(), r.top_k), ("dm", "ds", 8));
        assert!(id.is_none());
    }

    #[test]
    fn json_line_all_fields() {
        let line = r#"{"prompt":"p","id":"x","system_prompt":"s","model":"m","top_k":3}"#;
        let (r, id) = parse_line(line, &d()).unwrap();
        assert_eq!(prompt(&r), "p");
        assert_eq!((r.model.as_str(), r.system_prompt.as_str(), r.top_k), ("m", "s", 3));
        assert_eq!(id, Some(json!("x")));
    }

    #[test]
    fn object_without_prompt_is_plain() {
        let (r, _) = parse_line(r#"{"a":1}"#, &d()).unwrap();
        assert_eq!(prompt(&r), r#"{"a":1}"#);
    }

    #[test]
    fn non_json_is_plain() {
        let (r, _) = parse_line("{oops", &d()).unwrap();
        assert_eq!(prompt(&r), "{oops");
    }

    #[test]
    fn non_string_prompt_is_error() {
        assert!(parse_line(r#"{"prompt":5}"#, &d()).is_err());
    }

    #[test]
    fn bad_top_k_is_error() {
        assert!(parse_line(r#"{"prompt":"p","top_k":-1}"#, &d()).is_err());
    }

    #[test]
    fn overrides_beat_defaults() {
        let (r, _) = parse_line(r#"{"prompt":"p","model":"m"}"#, &d()).unwrap();
        assert_eq!((r.model.as_str(), r.system_prompt.as_str()), ("m", "ds"));
    }

    #[test]
    fn crlf_is_trimmed() {
        assert_eq!(prompt(&parse_line("hi\r", &d()).unwrap().0), "hi");
        let (_, id) = parse_line("{\"prompt\":\"p\",\"id\":\"i\"}\r", &d()).unwrap();
        assert_eq!(id, Some(json!("i")));
    }

    #[test]
    fn escaped_newline_preserved() {
        let (r, _) = parse_line(r#"{"prompt":"a\nb"}"#, &d()).unwrap();
        assert_eq!(prompt(&r), "a\nb");
    }

    #[test]
    fn record_ok_shape() {
        let r = Record::Ok { index: 3, id: Some(json!("x")), text: "t".into(), stats: None };
        assert_eq!(r.to_line(), r#"{"index":3,"id":"x","ok":true,"text":"t","stats":null}"#);
    }

    #[test]
    fn record_err_shape_omits_missing_id() {
        let r = Record::Err { index: 0, id: None, error: "boom".into() };
        assert_eq!(r.to_line(), r#"{"index":0,"ok":false,"error":"boom"}"#);
    }

    #[test]
    fn stats_serializes() {
        let v = serde_json::to_value(chatjimmy::Stats::default()).unwrap();
        assert!(v.get("decode_tokens").is_some());
    }

    async fn run(client: &chatjimmy::Client, lines: &[&str]) -> (bool, Vec<Value>) {
        let mut out = Vec::new();
        let ok = run_batch(client, lines.iter().map(|s| s.to_string()), &d(), 4, &HashSet::new(), &mut out)
            .await
            .unwrap();
        let recs = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        (ok, recs)
    }

    #[tokio::test]
    async fn blank_lines_skipped_and_indices_counted() {
        let client = chatjimmy::Client::new().unwrap(); // no network: both lines fail to parse
        let (ok, recs) = run(&client, &["", r#"{"prompt":5}"#, "   ", r#"{"prompt":6}"#]).await;
        assert!(!ok);
        let idx: Vec<_> = recs.iter().map(|r| r["index"].as_u64().unwrap()).collect();
        assert_eq!(idx, [0, 1]);
        assert!(recs.iter().all(|r| r["ok"] == false));
    }

    #[tokio::test]
    async fn empty_input_writes_nothing() {
        let client = chatjimmy::Client::new().unwrap();
        let (ok, recs) = run(&client, &[]).await;
        assert!(ok && recs.is_empty());
    }

    struct Closed;
    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn broken_pipe_stops_quietly() {
        let client = chatjimmy::Client::new().unwrap();
        let e = run_batch(&client, [r#"{"prompt":5}"#.to_string()], &d(), 1, &HashSet::new(), &mut Closed)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe);
    }

    #[tokio::test]
    async fn ids_and_indices_map_back() {
        let server = MockServer::start().await;
        for (p, reply) in [("a", "RA"), ("b", "RB")] {
            Mock::given(method("POST"))
                .and(body_string_contains(format!(r#""content":"{p}""#)))
                .respond_with(ResponseTemplate::new(200).set_body_string(format!("{reply}<|stats|>{{}}<|/stats|>")))
                .mount(&server)
                .await;
        }
        let client = chatjimmy::Client::builder().base_url(&server.uri()).build().unwrap();
        let (ok, recs) = run(&client, &["a", r#"{"prompt":"b","id":"B"}"#]).await;
        assert!(ok);
        let by = |i: u64| recs.iter().find(|r| r["index"] == i).unwrap();
        assert_eq!((by(0)["text"].as_str(), by(0).get("id")), (Some("RA"), None));
        assert_eq!((by(1)["text"].as_str(), by(1)["id"].as_str()), (Some("RB"), Some("B")));
    }

    #[test]
    fn error_keeps_the_id() {
        let (id, msg) = parse_line(r#"{"prompt":5,"id":"bad0"}"#, &d()).unwrap_err();
        assert_eq!(id, Some(json!("bad0")));
        assert!(msg.contains("prompt"));
    }

    #[test]
    fn numeric_id_is_echoed_unchanged() {
        let (_, id) = parse_line(r#"{"prompt":"p","id":7}"#, &d()).unwrap();
        assert_eq!(id, Some(json!(7)));
        let r = Record::Err { index: 0, id, error: "e".into() };
        assert_eq!(r.to_line(), r#"{"index":0,"id":7,"ok":false,"error":"e"}"#);
    }

    #[test]
    fn non_scalar_id_is_error() {
        assert!(parse_line(r#"{"prompt":"p","id":[1]}"#, &d()).is_err());
    }
}
