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
    for args in [["hello", "chat"], ["--stream", "ask"]] {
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
    let o = cli(&s, &["--system", "be brief", "chat"], &format!("a @Cargo.toml {pad}\nb {pad}\nc {pad}\n"));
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
    let o = cli(&s, &["chat"], &format!("a {pad}\nb {pad}\nfail {pad}\nhuge\nc\n"));
    assert_eq!(out(&o), "hi there\n".repeat(3), "{}", err(&o));
    assert_eq!(err(&o).matches("chatjimmy: error:").count(), 2, "{}", err(&o));
    assert_eq!(message_counts(&s).await, [1, 3, 3, 5, 3, 1, 5]);
}
