# chatjimmy

Unofficial client for the [chatjimmy.ai](https://chatjimmy.ai) API (Taalas HC1 inference): fast replies from a small
model (Llama 3.1 8B). The API has no authentication and may change or go offline at any time.

- **[Command line](#cli)**: ask questions about files or piped input, get shell commands suggested, chat, and run
  resumable batches.
- **[Rust library](#rust-library)**: async, with streaming, retries and concurrent batches.
- **[Python package](#python)**: async bindings over the Rust library.

```
cargo install --path crates/cli
git diff | chatjimmy "write a commit message for @-"
```

Whatever you send, including attached files, goes to a third-party service, and input is limited to about 6k tokens.

## Rust library

```rust
use chatjimmy::{ChatRequest, Chunk, Client, Message};
use futures::StreamExt;

#[tokio::main]
async fn main() -> chatjimmy::Result<()> {
    let client = Client::new()?;

    // Default: one call, full response + stats.
    let r = client.chat(ChatRequest::new([Message::user("Explain recursion")])).await?;
    println!("{} ({} tokens)", r.text, r.stats.map_or(0, |s| s.decode_tokens));

    // Opt-in streaming.
    let mut s = client.chat_stream(ChatRequest::new([Message::user("Write a haiku")])).await?;
    while let Some(chunk) = s.next().await {
        match chunk? {
            Chunk::Text(t) => print!("{t}"),
            Chunk::Done(stats) => println!("\n{:.0} tok/s", stats.decode_rate),
        }
    }

    // Many requests, at most 16 in flight. Results in input order, one Result per item:
    let reqs: Vec<_> = (0..100).map(|i| ChatRequest::new([Message::user(format!("{i}+1="))])).collect();
    let results = client.chat_many(reqs.clone(), 16).await;

    // ...or as they finish (index, result):
    let mut done = std::pin::pin!(client.chat_many_stream(reqs, 16));
    while let Some((i, r)) = done.next().await { println!("{i}: {:?}", r.map(|r| r.text)); }
    Ok(())
}
```

`Client` is cheap to `clone()`. `concurrency` is always explicit.

### Errors

`chatjimmy::Error`: `Http` (transport/timeout/JSON), `Status { code, body }`, `EmptyResponse` (HTTP 200 with
nothing in it; the server does this when input exceeds ~6k tokens), `BadStats`, `Decode`.
Connect errors, timeouts, 429 and 5xx are retried (3 times, exponential backoff with jitter).
On 429 and 503 a `Retry-After` in seconds sets the minimum wait, up to 30 s (HTTP dates are ignored).
Streaming retries only before the first byte; a mid-stream failure arrives as `Err`.
`ClientBuilder::timeout` applies to each attempt, not to the waits between them.

Not every overflow is an error: when a request has several messages, the server may silently drop some from the middle
instead of replying with nothing. Keep long conversations under the limit yourself (`chatjimmy chat` does).

### CLI as a library

The command's features are also a Rust library, `chatjimmy_cli` (in `crates/cli`), for other tools: `context`
(`@file` attachments), `shell`, `whole`, `chat`, `batch`, and `Defaults`. Add it with a path or git dependency on
`crates/cli`. Functions print to stdout and stderr the way the CLI does.

## Tests

```
cargo test                    # mocked; never touches the network
cargo test -- --ignored       # live smoke tests against chatjimmy.ai
cargo bench                   # criterion, against a local mock (5 ms per reply)
```

## Benchmark

Local mock with a fixed 5 ms reply delay, so this measures client overhead and concurrency, not the real
service. Wall time for N requests; the Python baseline (`bench/python_baseline.py`) is `requests` + a thread
pool doing the same POST-and-read-body, best of 5.

| N | concurrency | Rust (`chat_many`) | Python (`requests`) |
|---|---|---|---|
| 128 | 1 | 887 ms (144 req/s) | 1143 ms (112 req/s) |
| 128 | 8 | 116 ms (1107 req/s) | 237 ms (540 req/s) |
| 128 | 32 | 31 ms (4129 req/s) | 287 ms (446 req/s) |

Numbers are from one machine and one run; rerun both for your own.

## CLI

```
cargo install --path crates/cli     # installs `chatjimmy`

chatjimmy "Explain recursion"              # whole reply at once
chatjimmy "Explain @src/main.rs"           # attach files with @
git diff | chatjimmy "Review this: @-"     # attach piped input with @-
chatjimmy --whole "Any errors in @big.log?"  # read all of a long file, not just its start
chatjimmy "Write a haiku" --stream         # print as it arrives
echo "hi" | chatjimmy                      # prompt from stdin
chatjimmy "hi" --stats                     # stats JSON on stderr
chatjimmy '$ list files by size'           # suggest a shell command; edit it, Enter runs it
chatjimmy '$ sum column 2 of @sales.csv'   # same, with a file as context
chatjimmy chat                             # interactive multi-turn chat
chatjimmy batch prompts.txt -c 16          # many prompts, JSONL out (stdin if no file)
chatjimmy batch prompts.txt --resume out.jsonl   # to a file; rerun to finish what's missing or failed
```

`chatjimmy ask "..."` is the explicit form; use it when the prompt is itself a command name (`chatjimmy ask chat`).

Shared options: `--model`, `--system`, `--top-k`, `--base-url`.

### Files

`@name` in a prompt attaches that file, and its contents are **sent to chatjimmy.ai**. It works in prompts given
as an argument, in `chat` and in `$` prompts; not in `batch`, nor in a plain prompt read from stdin, where `@` is
usually code.

`@` takes a path, a glob (`@src/*.rs`, `@*.csv`) or part of a file name, searched in subfolders too. Up to 20 files
are sent, with the start of each text file (about 8 KB in total); a folder sends its names. What is attached is
printed to stderr.

Hidden files, and gitignored ones inside a git repo, are skipped unless you give their exact path (`@.env`).
An `@name` that matches nothing is left as is, with a warning. For names with spaces use a glob: `@my*file.csv`.

`@-` attaches what is piped to stdin, within the same 8 KB: `git diff | chatjimmy "write a commit message for @-"`.
It is an error if stdin is a terminal, empty, binary or not UTF-8. Without `@-`, stdin is not read when the prompt is an
argument. `@-` doesn't work in `chat` or in a prompt read from stdin. For a file named `-`, use `@./-`.

#### Long files: `--whole`

`chatjimmy --whole "what errors occur in @big.log?"` reads all of one text file, or of `@-`, up to 400 KB. It splits
the text into parts of up to 8 KB at line ends, asks the question about each (4 requests at a time), then combines
the answers, in several rounds if they are long. The **whole text is sent to chatjimmy.ai**; its size and the number
of parts are printed to stderr first. A file that fits in one request is sent as usual.

If any part fails, there is no answer, only an error. `--stream` and `--stats` apply to the final request. It doesn't
work with `$ ` prompts, folders, or more than one file. Expect seconds to a few minutes: the service sometimes stalls.

The model is small, so check what matters. In tests on one synthetic 90 KB log it named every kind of error and found
a fact stated on a single line, but it can also mix in something unrelated, or miss lines. Summaries were generic and
had wrong numbers. **Don't use it to count or add up**: asked for the number of error lines (30), it gave anything
from 17 to 39. Use `grep -c` for that.

### Shell commands

A prompt starting with `$ ` (dollar, space) asks for one bash command and puts it on an editable line. Enter runs
it, Ctrl-C cancels. It runs in a child bash, so `cd`, `export` and your aliases don't carry over, and it isn't
added to your shell history. If stdin or stdout isn't a terminal, the command is printed, not run. `--stream` is
ignored. Needs bash 4+.

The model also gets context, which is **sent to chatjimmy.ai**:

- By default, the current path and the names in that folder (not contents, not subfolders, at most 200).
- With `@name`, those files instead (see [Files](#files)): `chatjimmy '$ sum the price column in @sales.csv'`.

### Chat

`chatjimmy chat` reads one message per line from stdin and streams each reply to stdout. Every request carries
the conversation history. Files attached with `@` are sent again with every message until you attach others,
which replace them. `/reset` clears history and files, `/exit` (or `/quit`, or EOF) quits. The `> ` prompt goes to
stderr and only when stdin is a terminal, so piping works (`printf 'hi\nand again?\n' | chatjimmy chat`).
A failed turn prints `chatjimmy: error: ...` to stderr, is dropped from the history, and the session continues.
Set `--system`, `--model`, `--top-k` up front; history is in memory only.

To stay under the ~6k-token input limit, long chats forget their oldest messages: beyond about 18 KB (system prompt,
files and history), or if the server still sends an empty reply, the oldest exchanges are left out, with a warning on
stderr. The system prompt, files and your newest message are always sent, so those alone can still be too long.
Dense code uses more tokens per byte, so a chat full of it can lose messages from the middle without a warning.

### Batch

Each non-blank input line is a plain prompt, or a JSON object with a string `prompt` and optional `id`,
`system_prompt`, `model`, `top_k` (these override the shared options). Detection is per line, so a plain prompt
that is itself a JSON object with a `prompt` field is treated as a request.

One JSON line per request is written to stdout as each finishes (completion order):

```
{"index":0,"id":"x","ok":true,"text":"...","stats":{...}}
{"index":1,"ok":false,"error":"..."}
```

`index` is the 0-based position among non-blank input lines; `id` (a string or number) is echoed unchanged and appears only if the request had one, including on error records. A leading UTF-8 BOM is ignored.
Exit codes: `0` all succeeded, `2` some failed (including unparseable lines), `1` fatal (unreadable file, bad
arguments). If the reader closes the pipe (`| head`), the run stops with `0`, even if some requests had failed.
`-c 0` means `-c 1`. `ask` exits `0` or `1`. Errors go to stderr as `chatjimmy: error: ...`. The whole input is read into
memory before the run starts.

`--resume FILE` writes the records to `FILE` instead. Run the same command again after an interruption or failures:
successful records are kept, failed ones are dropped, and only those and the missing lines are sent. Exit code `0`
then means every input line has succeeded. If `FILE` isn't a batch output, or its records don't match the input's
line count or `id`s, the run stops and `FILE` is left untouched. Changed prompt text without an `id` can't be
detected. Don't run two batches on the same `FILE` at once.

## Python

Async-first bindings over the Rust core (`crates/py`, import name `chatjimmy`).

```
cd crates/py
uv sync --no-install-project --group dev
uv run --no-sync maturin develop          # or: maturin build --release, then pip install the wheel
uv run --no-sync pytest                   # mocked tests; `pytest -m live` hits the real service
```

```python
import asyncio
from chatjimmy import ChatRequest, Client, Message

async def main():
    client = Client()
    print(await client.ask("hi"))

    req = ChatRequest([Message.user("Write a haiku")], system_prompt="Be brief", top_k=4)
    print((await client.chat(req)).text)

    stream = client.chat_stream(req)             # opt-in streaming
    async for chunk in stream:
        print(chunk, end="", flush=True)
    print(stream.stats)                          # Stats once the stream has ended

    reqs = [ChatRequest([Message.user(f"{i}+1=")]) for i in range(100)]
    results = await client.chat_many(reqs, concurrency=16)   # input order; items are ChatResponse or ChatJimmyError
    async for i, r in client.chat_many_stream(reqs, concurrency=16):  # completion order
        ...

asyncio.run(main())
```

Errors derive from `ChatJimmyError`: `HttpError`, `StatusError` (`.code`, `.body`), `EmptyResponseError`,
`BadStatsError`, `DecodeError`. Batch failures are returned as values, like
`asyncio.gather(..., return_exceptions=True)`. Cancelling a task (or `asyncio.wait_for` timing out) aborts the
request. `Message` has only `user`/`assistant`/`system` constructors.

Before publishing: check that the `chatjimmy` name is free on PyPI.
