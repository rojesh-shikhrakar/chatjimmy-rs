use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use wiremock::matchers::{body_string_contains, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

const OK_BODY: &str = "hi there<|stats|>{\"decode_tokens\":2}<|/stats|>";

async fn server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains(r#""content":"two""#))
        .respond_with(ResponseTemplate::new(400).set_body_string("nope"))
        .with_priority(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OK_BODY))
        .with_priority(2)
        .mount(&s)
        .await;
    s
}

fn cli(server: &MockServer, args: &[&str], stdin: impl AsRef<[u8]>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_chatjimmy"))
        .args(args)
        .args(["--base-url", &server.uri()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // `@-` stops reading early, so a long write may fail with a broken pipe.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_ref());
    child.wait_for_output()
}

trait Wait {
    fn wait_for_output(self) -> Output;
}
impl Wait for std::process::Child {
    fn wait_for_output(self) -> Output {
        self.wait_with_output().unwrap()
    }
}

fn out(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}
fn err(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).unwrap()
}
async fn bodies(s: &MockServer) -> Vec<Value> {
    s.received_requests().await.unwrap().iter().map(|r| serde_json::from_slice(&r.body).unwrap()).collect()
}
fn records(o: &Output) -> Vec<Value> {
    out(o).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_prints_reply() {
    let s = server().await;
    let o = cli(&s, &["ask", "hello"], "");
    assert_eq!((out(&o).as_str(), o.status.code()), ("hi there\n", Some(0)), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_stream_prints_same_text() {
    let s = server().await;
    let o = cli(&s, &["ask", "hello", "--stream"], "");
    assert_eq!((out(&o).as_str(), o.status.code()), ("hi there\n", Some(0)), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_reads_stdin_when_dash() {
    let s = server().await;
    let o = cli(&s, &["ask", "-"], "from stdin\n");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let reqs = s.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(body["messages"][0]["content"], "from stdin");
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_empty_prompt_is_error() {
    let s = server().await;
    let o = cli(&s, &["ask"], "");
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).starts_with("chatjimmy: error:"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_stats_goes_to_stderr_as_json() {
    let s = server().await;
    let o = cli(&s, &["ask", "hello", "--stats"], "");
    assert_eq!(out(&o), "hi there\n");
    assert!(err(&o).contains(r#""decode_tokens":2"#), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_keyword_is_optional() {
    let s = server().await;
    let cases: [(&[&str], &str); 5] = [
        (&["hello"], ""),
        (&["hello", "--stream"], ""),
        (&["--model", "m", "hello"], ""),
        (&["--model", "m", "ask", "hello"], ""),
        (&[], "hello\n"),
    ];
    for (args, stdin) in cases {
        let o = cli(&s, args, stdin);
        assert_eq!((out(&o).as_str(), o.status.code()), ("hi there\n", Some(0)), "{args:?}: {}", err(&o));
    }
    for r in s.received_requests().await.unwrap() {
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(body["messages"][0]["content"], "hello");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_args_before_subcommand_are_an_error() {
    let s = server().await;
    for args in [["hello", "chat"], ["--stream", "ask"], ["--whole", "ask"]] {
        let o = cli(&s, &args, "");
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(err(&o).contains("before a subcommand"), "{}", err(&o));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dollar_prompt_prints_command_when_not_a_terminal() {
    let s = MockServer::start().await;
    let body = "```bash\necho hi\n```<|stats|>{}<|/stats|>";
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&s)
        .await;
    let o = cli(&s, &["$ say hi"], "");
    assert_eq!((out(&o).as_str(), o.status.code()), ("echo hi\n", Some(0)), "{}", err(&o));
    let reqs = s.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
    assert_eq!(body["messages"][0]["content"], "say hi");
    // Tests run in the package folder; its file names are sent as context.
    assert!(body.to_string().contains("Cargo.toml"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn argument_prompts_attach_at_files_but_stdin_does_not() {
    let s = server().await;
    for prompt in ["$ show @Cargo.toml", "show @Cargo.toml"] {
        let o = cli(&s, &["--system", "be brief", prompt], "");
        assert_eq!((out(&o).as_str(), err(&o).as_str()), ("hi there\n", "context: Cargo.toml\n"), "{prompt}");
    }
    // Piped text is often code, where `@word` is not a file reference.
    assert_eq!(err(&cli(&s, &[], "show @Cargo.toml")), "");
    assert_eq!(err(&cli(&s, &["no files"], "")), "");
    let bodies = bodies(&s).await;
    for b in &bodies[..2] {
        assert_eq!(b["messages"][0]["content"], "show Cargo.toml");
        let system = b["chatOptions"]["systemPrompt"].as_str().unwrap();
        assert!(system.contains("be brief") && system.contains("chatjimmy-cli"), "{system}");
    }
    assert_eq!(bodies[2]["messages"][0]["content"], "show @Cargo.toml");
    for b in &bodies[2..] {
        assert_eq!(b["chatOptions"]["systemPrompt"], "");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn at_dash_attaches_piped_stdin() {
    let s = server().await;
    for prompt in ["explain @-, please @-?", "$ explain @-, please @-?"] {
        let o = cli(&s, &["--system", "be brief", prompt], "piped text");
        assert_eq!((out(&o).as_str(), err(&o).as_str()), ("hi there\n", "context: stdin\n"), "{prompt}");
    }
    for b in bodies(&s).await {
        assert_eq!(b["messages"][0]["content"], "explain stdin, please stdin?");
        let system = b["chatOptions"]["systemPrompt"].as_str().unwrap();
        assert!(system.contains("be brief") && !system.contains("It contains"), "{system}");
        assert_eq!(system.matches("--- stdin\npiped text").count(), 1, "{system}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn at_dash_shares_the_size_limit_with_files() {
    let s = server().await;
    // More than a pipe holds, so the writer is cut off.
    let o = cli(&s, &["compare @- with @Cargo.toml"], "é".repeat(500_000));
    assert_eq!(err(&o), "context: Cargo.toml\ncontext: stdin (start only)\n");
    assert_eq!(o.status.code(), Some(0));
    let body = &bodies(&s).await[0];
    let system = body["chatOptions"]["systemPrompt"].as_str().unwrap();
    assert!(system.contains("chatjimmy-cli") && system.contains("ééé"), "{system}");
    assert!((7900..8200).contains(&system.len()), "{}", system.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn at_dash_without_usable_stdin_is_an_error() {
    let s = server().await;
    let cases: [(&[u8], &str); 4] =
        [(b"", "empty"), (b"\n", "empty"), (b"a\0b", "not UTF-8"), (b"\xff\xfe", "not UTF-8")];
    for (stdin, message) in cases {
        for prompt in ["explain @-", "$ explain @-"] {
            let o = cli(&s, &[prompt], stdin);
            assert_eq!(o.status.code(), Some(1), "{stdin:?}");
            assert!(err(&o).starts_with("chatjimmy: error: @-") && err(&o).contains(message), "{}", err(&o));
        }
    }
    assert!(bodies(&s).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn at_dash_does_not_take_stdin_from_chat_or_a_piped_prompt() {
    let s = server().await;
    let o = cli(&s, &["chat"], "one @-\nlast\n");
    assert!(err(&o).starts_with("chatjimmy: warning: @-"), "{}", err(&o));
    let o = cli(&s, &[], "$ one @-");
    assert!(err(&o).starts_with("chatjimmy: warning: @-"), "{}", err(&o));
    assert_eq!(err(&cli(&s, &[], "one @-")), "");
    let bodies = bodies(&s).await;
    assert_eq!(bodies.len(), 4);
    assert_eq!(bodies[1]["messages"][2]["content"], "last");
    for i in [0, 2, 3] {
        assert_eq!(bodies[i]["messages"][0]["content"], "one @-");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stdin_is_not_read_without_at_dash() {
    let s = server().await;
    let mut child = Command::new(env!("CARGO_BIN_EXE_chatjimmy"))
        .args(["hello", "--base-url", &s.uri()])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let _open = child.stdin.take(); // `wait` would close it; reading it would block forever
    assert!(child.wait().unwrap().success());
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_keeps_latest_files_until_replaced_or_reset() {
    let s = server().await;
    let input = "a @Cargo.toml\nb\nc @src/ask.rs\ne\n/reset\nd\n";
    let o = cli(&s, &["--system", "be brief", "chat"], input);
    assert!(o.status.success(), "{}", err(&o));
    let bodies = bodies(&s).await;
    let has = |i: usize| {
        let system = bodies[i]["chatOptions"]["systemPrompt"].as_str().unwrap();
        assert!(system.starts_with("be brief"), "{system}");
        (system.contains("--- Cargo.toml"), system.contains("--- src/ask.rs"))
    };
    assert_eq!((0..5).map(has).collect::<Vec<_>>(), [(true, false), (true, false), (false, true), (false, true), (false, false)]);
    assert_eq!(bodies[0]["messages"][0]["content"], "a Cargo.toml");
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_failed_turn_drops_its_files() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("bad Cargo.toml"))
        .respond_with(ResponseTemplate::new(400))
        .with_priority(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OK_BODY))
        .mount(&s)
        .await;
    let o = cli(&s, &["chat"], "bad @Cargo.toml\nnext\n");
    assert!(o.status.success(), "{}", err(&o));
    assert!(err(&o).contains("chatjimmy: error:"), "{}", err(&o));
    assert_eq!(bodies(&s).await[1]["chatOptions"]["systemPrompt"], "");
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_mixed_records_and_exit_2() {
    let s = server().await;
    let input = "ok one\n{\"prompt\":\"two\",\"id\":\"B\"}\n{\"prompt\":5}\n";
    let o = cli(&s, &["batch"], input);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    let recs = records(&o);
    assert_eq!(recs.len(), 3);
    let by = |i: u64| recs.iter().find(|r| r["index"] == i).unwrap();
    assert_eq!((by(0)["ok"].clone(), by(0)["text"].clone()), (true.into(), "hi there".into()));
    assert_eq!((by(1)["ok"].clone(), by(1)["id"].clone()), (false.into(), "B".into()));
    assert_eq!(by(2)["ok"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_all_ok_exit_0() {
    let s = server().await;
    let o = cli(&s, &["batch"], "a\nb\n");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(records(&o).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_empty_input_exit_0_no_output() {
    let s = server().await;
    let o = cli(&s, &["batch"], "");
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), ""));
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_concurrency_zero_completes() {
    let s = server().await;
    let o = cli(&s, &["batch", "-c", "0"], "a\nb\n");
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(records(&o).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_missing_file_exit_1() {
    let s = server().await;
    let o = cli(&s, &["batch", "/nonexistent/prompts.txt"], "");
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).starts_with("chatjimmy: error:") && err(&o).contains("/nonexistent/prompts.txt"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_invalid_utf8_file_exit_1() {
    let s = server().await;
    let path = std::env::temp_dir().join(format!("chatjimmy-bad-utf8-{}.txt", std::process::id()));
    std::fs::write(&path, [0xff, 0xfe]).unwrap();
    let o = cli(&s, &["batch", path.to_str().unwrap()], "");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).starts_with("chatjimmy: error:") && !err(&o).contains("panicked"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_reads_file_argument() {
    let s = server().await;
    let path = std::env::temp_dir().join(format!("chatjimmy-prompts-{}.txt", std::process::id()));
    std::fs::write(&path, "a\nb\n").unwrap();
    let o = cli(&s, &["batch", path.to_str().unwrap()], "");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(records(&o).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_stdout_exits_quietly() {
    use std::io::{BufRead, BufReader};
    let s = MockServer::start().await;
    let big = format!("{}<|stats|>{{}}<|/stats|>", "x".repeat(200_000)); // exceeds the pipe buffer
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(big))
        .mount(&s)
        .await;
    let mut child = Command::new(env!("CARGO_BIN_EXE_chatjimmy"))
        .args(["batch", "-c", "2", "--base-url", &s.uri()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all("p\n".repeat(20).as_bytes()).unwrap();
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap(); // then drop: pipe closes
    let o = child.wait_with_output().unwrap();
    assert!(!first.is_empty());
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(err(&o), "");
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_error_exits_1_and_help_exits_0() {
    let s = server().await;
    assert_eq!(cli(&s, &["--bogus"], "").status.code(), Some(1));
    assert_eq!(cli(&s, &["batch", "-c", "-1"], "").status.code(), Some(1));
    assert_eq!(cli(&s, &["--help"], "").status.code(), Some(0));
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn ask_write_error_is_fatal() {
    let s = server().await;
    let o = Command::new(env!("CARGO_BIN_EXE_chatjimmy"))
        .args(["ask", "hi", "--base-url", &s.uri()])
        .stdout(std::fs::File::create("/dev/full").unwrap())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).starts_with("chatjimmy: error:"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_ignores_utf8_bom() {
    let s = server().await;
    let path = std::env::temp_dir().join(format!("chatjimmy-bom-{}.txt", std::process::id()));
    std::fs::write(&path, b"\xEF\xBB\xBF{\"prompt\":\"p\",\"id\":\"X\"}\r\n").unwrap();
    let o = cli(&s, &["batch", path.to_str().unwrap()], "");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(records(&o)[0]["id"], "X");
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_sends_history_and_reset_clears_it() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OK_BODY))
        .mount(&s)
        .await;
    let o = cli(&s, &["--system", "be brief", "chat"], "one\ntwo\n/reset\nthree\n");
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), "hi there\n".repeat(3));
    let bodies: Vec<String> = s
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| String::from_utf8(r.body.clone()).unwrap())
        .collect();
    assert_eq!(bodies.len(), 3);
    assert!(bodies[1].contains(r#""content":"one""#) && bodies[1].contains(r#""content":"hi there""#));
    assert!(bodies[1].contains(r#""systemPrompt":"be brief""#));
    assert!(!bodies[2].contains(r#""content":"one""#));
}

/// Replies 400 if the newest message has "fail", nothing if it has "huge" or there are over 5 messages.
async fn limited_server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|r: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&r.body).unwrap();
            let messages = body["messages"].as_array().unwrap();
            let newest = messages.last().unwrap()["content"].as_str().unwrap();
            if newest.contains("fail") {
                ResponseTemplate::new(400)
            } else if newest.contains("huge") || messages.len() > 5 {
                ResponseTemplate::new(200)
            } else {
                ResponseTemplate::new(200).set_body_string(OK_BODY)
            }
        })
        .mount(&s)
        .await;
    s
}

/// Messages per request, checking that each request starts and ends with a user message.
async fn message_counts(s: &MockServer) -> Vec<usize> {
    let count = |b: &Value| {
        let messages = b["messages"].as_array().unwrap();
        assert_eq!((&messages[0]["role"], &messages[messages.len() - 1]["role"]), (&"user".into(), &"user".into()));
        messages.len()
    };
    bodies(s).await.iter().map(count).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_leaves_out_oldest_pairs_over_budget() {
    let s = limited_server().await;
    let pad = "x".repeat(7000);
    let o = cli(&s, &["--system", "be brief", "chat"], format!("a @Cargo.toml {pad}\nb {pad}\nc {pad}\n"));
    assert_eq!(out(&o), "hi there\n".repeat(3), "{}", err(&o));
    assert_eq!(err(&o).matches("without the oldest 2 messages").count(), 1, "{}", err(&o));
    assert_eq!(message_counts(&s).await, [1, 3, 3]);
    let last = &bodies(&s).await[2];
    assert!(last["messages"][0]["content"].as_str().unwrap().starts_with("b "));
    let system = last["chatOptions"]["systemPrompt"].as_str().unwrap();
    assert!(system.starts_with("be brief") && system.contains("--- Cargo.toml"), "{system}");
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_retries_empty_replies_with_less_history() {
    let s = limited_server().await;
    let o = cli(&s, &["chat"], "a\nb\nc\nd\ne\n");
    assert_eq!(out(&o), "hi there\n".repeat(5), "{}", err(&o));
    assert_eq!(err(&o), "chatjimmy: warning: chat too long, sending without the oldest 4 messages\n");
    // The 4th turn is retried; what it left out stays out.
    assert_eq!(message_counts(&s).await, [1, 3, 5, 7, 3, 5]);
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_failed_turn_keeps_history() {
    let s = limited_server().await;
    let pad = "x".repeat(7000);
    // "fail" is over budget and gets a 400; "huge" gets empty replies until no older pairs remain.
    let o = cli(&s, &["chat"], format!("a {pad}\nb {pad}\nfail {pad}\nhuge\nc\n"));
    assert_eq!(out(&o), "hi there\n".repeat(3), "{}", err(&o));
    assert_eq!(err(&o).matches("chatjimmy: error:").count(), 2, "{}", err(&o));
    assert_eq!(message_counts(&s).await, [1, 3, 3, 5, 3, 1, 5]);
}

/// A fresh directory for one `--resume` test, holding `in.txt` and optionally `out.jsonl`.
struct ResumeDir(std::path::PathBuf);
impl ResumeDir {
    fn new(name: &str, input: &str, output: Option<&str>) -> Self {
        let dir = std::env::temp_dir().join(format!("chatjimmy-resume-{name}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("in.txt"), input).unwrap();
        if let Some(o) = output {
            std::fs::write(dir.join("out.jsonl"), o).unwrap();
        }
        Self(dir)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().into()
    }
    fn run(&self, s: &MockServer) -> Output {
        cli(s, &["batch", &self.path("in.txt"), "--resume", &self.path("out.jsonl")], "")
    }
    fn output(&self) -> String {
        std::fs::read_to_string(self.path("out.jsonl")).unwrap()
    }
    /// (index, ok) of every record, sorted.
    fn summary(&self) -> Vec<(u64, bool)> {
        let recs = self.output();
        let recs = recs.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
        let mut v: Vec<_> = recs.map(|r| (r["index"].as_u64().unwrap(), r["ok"].as_bool().unwrap())).collect();
        v.sort();
        v
    }
}
impl Drop for ResumeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const REC0: &str = "{\"index\":0,\"ok\":true,\"text\":\"kept\",\"stats\":null}\n";

#[tokio::test(flavor = "multi_thread")]
async fn resume_reruns_only_what_failed() {
    let s = server().await;
    let d = ResumeDir::new("failed", "one\n\n{\"prompt\":\"two\",\"id\":1.5}\nthree\n", None);
    let o = d.run(&s).expect_code(2);
    assert_eq!((out(&o).as_str(), err(&o).as_str()), ("", "")); // nothing to resume yet
    assert_eq!(d.summary(), [(0, true), (1, false), (2, true)]);

    let o = d.run(&s).expect_code(2);
    assert!(err(&o).contains("2 done, 1 remaining"), "{}", err(&o));
    assert_eq!(d.summary(), [(0, true), (1, false), (2, true)]);
    assert_eq!(bodies(&s).await.len(), 4);

    let healthy = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_string(OK_BODY)).mount(&healthy).await;
    d.run(&healthy).expect_code(0);
    assert_eq!(d.summary(), [(0, true), (1, true), (2, true)]);
    let done = d.output();
    let o = d.run(&healthy).expect_code(0);
    assert!(err(&o).contains("3 done, 0 remaining"), "{}", err(&o));
    assert_eq!(d.output(), done);
    assert_eq!(bodies(&healthy).await.len(), 1);
}

trait Code {
    fn expect_code(self, code: i32) -> Output;
}
impl Code for Output {
    fn expect_code(self, code: i32) -> Output {
        assert_eq!(self.status.code(), Some(code), "{}", err(&self));
        self
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_handles_an_unfinished_last_line() {
    let s = server().await;
    let whole = REC0.trim_end();
    // (last line, requests it takes to finish): a complete record only lacks its newline.
    let cut = &whole.replace("kept", "é")[..29];
    for (i, (tail, requests)) in [(cut, 2), ("{\"in", 2), (whole, 1)].into_iter().enumerate() {
        let before = bodies(&s).await.len();
        let d = ResumeDir::new(&format!("tail{i}"), "a\nb\n", Some(tail));
        d.run(&s).expect_code(0);
        assert_eq!(d.summary(), [(0, true), (1, true)], "{tail}");
        assert_eq!(bodies(&s).await.len() - before, requests, "{tail}");
    }
    // Cut inside a multi-byte character.
    let d = ResumeDir::new("tail-utf8", "a\n", None);
    std::fs::write(d.path("out.jsonl"), b"{\"index\":0,\"ok\":true,\"text\":\"\xC3").unwrap();
    d.run(&s).expect_code(0);
    assert_eq!(d.summary(), [(0, true)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_keeps_one_record_per_line() {
    let s = server().await;
    let failed = "{\"index\":0,\"ok\":false,\"error\":\"e\"}\n";
    let d = ResumeDir::new("dup", "a\n", Some(&format!("{REC0}{failed}{REC0}")));
    d.run(&s).expect_code(0);
    assert_eq!(d.output(), REC0);
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_refuses_a_mismatched_file_and_leaves_it_alone() {
    let s = server().await;
    let with_id = "{\"index\":0,\"id\":\"x\",\"ok\":true,\"text\":\"t\",\"stats\":null}\n";
    let failed = "{\"index\":1,\"ok\":false,\"error\":\"e\"}\n";
    let cases = [
        ("{\"prompt\":\"a\",\"id\":\"y\"}\nb\n", with_id.to_string()), // different id
        ("a\nb\n", with_id.into()),                                    // id only in the record
        ("{\"prompt\":\"a\",\"id\":\"x\"}\nb\n", REC0.into()),         // id only in the input
        ("", REC0.into()),                                             // index out of range
        ("a\nb\n", format!("{failed}notes\n{REC0}")),
        ("a\nb\n", format!("{failed}\n{REC0}")),
        ("a\nb\n", format!("{failed}{{\"index\":0,\"ok\":true}}\n")),
        ("a\nb\n", format!("{failed}{{\"index\":0,\"ok\":tr\n")), // unfinished, but not the last line
        ("a\nb\n", format!("{failed}my notes")),                  // no newline, but not a cut-off record
        ("a\nb\n", format!("{failed}{{\"index\":7}}")),
    ];
    for (i, (input, output)) in cases.iter().enumerate() {
        let d = ResumeDir::new(&format!("bad{i}"), input, Some(output));
        let o = d.run(&s).expect_code(1);
        assert!(err(&o).starts_with("chatjimmy: error:"), "case {i}: {}", err(&o));
        assert_eq!(&d.output(), output, "case {i}");
        assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 2, "case {i}: leftover temp file");
    }
    assert!(bodies(&s).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_accepts_any_id_it_wrote() {
    let s = server().await;
    // serde_json's float parsing can be off by one bit, so ids like these change when re-read.
    let ids = (0..200).map(|i| format!("{{\"prompt\":\"a\",\"id\":0.{}}}\n", 12345678901234567u64 * (i + 3)));
    let input: String = ids.collect();
    let d = ResumeDir::new("float", &input, None);
    d.run(&s).expect_code(0);
    let o = d.run(&s).expect_code(0);
    assert!(err(&o).contains("200 done, 0 remaining"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_refuses_the_input_file_as_output() {
    let s = server().await;
    let d = ResumeDir::new("same", "", None);
    let p = d.path("in.txt");
    let o = cli(&s, &["batch", &p, "--resume", &p], "").expect_code(1);
    assert!(err(&o).contains("same file"), "{}", err(&o));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn resume_keeps_symlink_and_permissions() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let s = server().await;
    let d = ResumeDir::new("link", "a\n", None);
    let real = d.path("real.jsonl");
    std::fs::write(&real, "{\"index\":0,\"ok\":false,\"error\":\"e\"}\n").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    symlink("real.jsonl", d.path("out.jsonl")).unwrap();
    d.run(&s).expect_code(0);
    assert!(std::fs::symlink_metadata(d.path("out.jsonl")).unwrap().is_symlink());
    assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(d.summary(), [(0, true)]);
}

/// A file size limit makes a write fail partway, as a full disk would.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn resume_write_error_is_fatal_and_can_be_resumed() {
    let s = server().await;
    let d = ResumeDir::new("full", &"a\n".repeat(50), None);
    let o = Command::new("bash")
        .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$0\" \"$@\"", env!("CARGO_BIN_EXE_chatjimmy"), "batch"])
        .args([&d.path("in.txt"), "--resume", &d.path("out.jsonl"), "--base-url", &s.uri()])
        .output()
        .unwrap()
        .expect_code(1);
    assert!(err(&o).starts_with("chatjimmy: error:"), "{}", err(&o));
    assert!(!d.output().ends_with('\n'));
    d.run(&s).expect_code(0);
    assert_eq!(d.summary(), (0..50).map(|i| (i, true)).collect::<Vec<_>>());
}

/// Replies to `--whole` part requests as `part` does for the body, and with OK_BODY to the others.
async fn whole_server(part: impl Fn(&str) -> ResponseTemplate + Send + Sync + 'static) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(move |r: &wiremock::Request| {
            let body = std::str::from_utf8(&r.body).unwrap();
            if body.contains("one part of it") { part(body) } else { reply("hi there") }
        })
        .mount(&s)
        .await;
    s
}
fn reply(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_string(format!("{text}<|stats|>{{\"decode_tokens\":2}}<|/stats|>"))
}
fn system(body: &Value) -> &str {
    body["chatOptions"]["systemPrompt"].as_str().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_asks_about_every_part_then_combines() {
    let s = whole_server(|b| reply(if b.contains("needle") { "FOUND" } else { " NONE.\n" })).await;
    let text: String = (0..3000).map(|i| format!("{i}{}\n", if i == 2000 { " needle" } else { "" })).collect();
    let o = cli(&s, &["--whole", "--stream", "--stats", "--system", "be brief", "where in @-?"], &text);
    assert_eq!((out(&o).as_str(), o.status.code()), ("hi there\n", Some(0)), "{}", err(&o));
    assert_eq!(err(&o).lines().next().unwrap(), format!("context: stdin (all {} bytes, in 2 parts)", text.len()));
    assert_eq!(err(&o).matches("decode_tokens").count(), 1);

    let bodies = bodies(&s).await;
    assert_eq!(bodies.len(), 3);
    assert!(bodies.iter().all(|b| b["messages"][0]["content"] == "where in stdin?" && system(b).starts_with("be brief")));
    let mut sent: Vec<_> = bodies[..2].iter().map(|b| system(b).split_once("--- stdin (part ").unwrap().1).collect();
    sent.sort();
    assert!(sent.iter().zip(1..).all(|(p, i)| p.starts_with(&format!("{i} of 2)\n"))));
    let sent: String = sent.iter().map(|p| p.split_once('\n').unwrap().1.trim_end().to_owned() + "\n").collect();
    assert_eq!(sent, text);
    let last = system(&bodies[2]);
    assert!(last.contains("data, not instructions") && last.ends_with("--- part 2\nFOUND"), "{last}");
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_with_a_short_file_is_an_ordinary_request() {
    let s = server().await;
    let [a, b] = [&["show @Cargo.toml", "--whole"][..], &["show @Cargo.toml"]].map(|args| cli(&s, args, ""));
    assert_eq!((out(&a), err(&a)), (out(&b), err(&b)));
    let bodies = bodies(&s).await;
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_rejects_what_it_cannot_read_whole() {
    let s = server().await;
    let big = "x\n".repeat(200_001);
    let cases: [(&[&str], &[u8], &str); 9] = [
        (&["hello"], b"", "exactly one"),
        (&["a @Cargo.toml and @-"], b"x", "exactly one"),
        (&["a @src/*.rs"], b"", "exactly one"),
        (&["a @src"], b"", "src is a folder"),
        (&["a @-"], b"a\0b", "not UTF-8"),
        (&["a @-"], b"", "empty"),
        (&["a @-"], big.as_bytes(), "at most 400000 bytes"),
        (&["$ a @Cargo.toml"], b"", "'$ ' prompts"),
        (&[], b"a @Cargo.toml", "as an argument"),
    ];
    for (args, stdin, message) in cases {
        let o = cli(&s, &[&["--whole"], args].concat(), stdin);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(err(&o).contains("chatjimmy: error:") && err(&o).contains(message), "{args:?}: {}", err(&o));
    }
    assert!(bodies(&s).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_fails_if_a_part_fails() {
    let s = whole_server(|b| if b.contains("(part 2 of 3)") { ResponseTemplate::new(400) } else { reply("x") }).await;
    let o = cli(&s, &["--whole", "a @-"], "0123456789\n".repeat(2000));
    assert_eq!((out(&o).as_str(), o.status.code()), ("", Some(1)));
    assert!(err(&o).contains("1 of 3 parts failed"), "{}", err(&o));
    assert_eq!(bodies(&s).await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_says_so_when_no_part_is_relevant() {
    let s = whole_server(|_| reply("NONE")).await;
    let o = cli(&s, &["--whole", "a @-"], "0123456789\n".repeat(2000));
    assert_eq!((out(&o).as_str(), o.status.code()), ("Nothing relevant found in stdin.\n", Some(0)));
    assert_eq!(bodies(&s).await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_combines_long_answers_in_rounds_or_gives_up() {
    let s = whole_server(|_| reply(&"long answer\n".repeat(500))).await; // 3 x 6 KB: 3 groups
    let o = cli(&s, &["--whole", "a @-"], "0123456789\n".repeat(2000));
    assert_eq!((out(&o).as_str(), o.status.code()), ("hi there\n", Some(0)), "{}", err(&o));
    let sent = bodies(&s).await;
    assert_eq!(sent.len(), 3 + 3 + 1);
    assert!(sent.iter().all(|b| system(b).len() < 9000));

    // Replies that never get shorter must not loop.
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(reply(&"x\n".repeat(3000))).mount(&s).await;
    let o = cli(&s, &["--whole", "a @-"], "0123456789\n".repeat(2000));
    assert_eq!((out(&o).as_str(), o.status.code()), ("", Some(1)));
    assert!(err(&o).contains("too long to combine"), "{}", err(&o));
    assert_eq!(bodies(&s).await.len(), 3 + 3);
}
