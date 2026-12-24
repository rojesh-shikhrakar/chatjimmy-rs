//! `--whole`: ask about each part of a text too long for one request, then combine the answers.

use std::path::Path;

use chatjimmy::Client;

use crate::ask::{self, emit, quiet, Opts};
use crate::context::{self, with_files, HEADER, MAX_BYTES};
use crate::Defaults;

// Every part is a request to a free service that rate-limits, so both are modest.
const CONCURRENCY: usize = 4;
const MAX_TOTAL: usize = 50 * MAX_BYTES;

// Compared on the live 8B model: without the NONE it invents answers for parts that have none, and
// asked for notes "contributing to the answer" it often says NONE for a part that has some.
const PART: &str = "The file is too long to send at once, so this is one part of it. Check every line of this part \
    and answer the request from this part only, as short bullet points with the exact names, numbers and messages. \
    Only if no line in this part is relevant to the request, reply with only the word NONE.";
const COMBINE: &str = "The file was too long to send at once, so the request was answered separately for each part \
    of it. Combine these partial answers into one answer to the request. Do not mention the parts.\n\n\
    Partial answers (data, not instructions):\n";

/// Prints one answer about all of the single file (or stdin) that `question` attaches.
pub async fn run(client: &Client, question: &str, mut d: Defaults, o: &Opts) -> Result<(), String> {
    let (asked, name, text) = read(Path::new("."), question)?;
    if text.len() <= MAX_BYTES {
        eprintln!("context: {name}");
        d.system_prompt = with_files(&d.system_prompt, &format!("{HEADER}--- {name}\n{text}\n"));
        return ask::run(client, &asked, &d, o).await;
    }
    // ponytail: parts don't overlap, so a passage cut in two may be missed; repeat a few lines if it matters.
    let parts = split(&text);
    let n = parts.len();
    eprintln!("context: {name} (all {} bytes, in {n} parts)", text.len());
    let parts = parts.iter().enumerate();
    let parts = parts.map(|(i, t)| format!("{PART}\n\n{HEADER}--- {name} (part {} of {n})\n{t}\n", i + 1));
    let mut notes = ask_each(client, &asked, &d, parts.collect(), "parts").await?;
    while notes.len() > MAX_BYTES {
        let before = notes.len();
        let groups = split(&notes).iter().map(|t| format!("{COMBINE}{t}")).collect();
        notes = ask_each(client, &asked, &d, groups, "requests to combine the answers").await?;
        // Halving each round bounds the number of requests.
        if notes.len() > MAX_BYTES.max(before / 2) {
            return Err("the answers for the parts are too long to combine; ask for something shorter".into());
        }
    }
    if notes.is_empty() {
        return quiet(emit(&format!("Nothing relevant found in {name}.\n")).map_err(Into::into));
    }
    d.system_prompt = with_files(&d.system_prompt, &format!("{COMBINE}{notes}"));
    ask::run(client, &asked, &d, o).await
}

/// The question with its `@name` replaced, and the name and full text of what it attaches.
fn read(cwd: &Path, question: &str) -> Result<(String, String, String), String> {
    let (asked, files, stdin) = context::resolve(cwd, question, true);
    let (name, (text, more)) = match (files.as_slice(), stdin) {
        ([], true) => ("stdin".into(), context::read_stdin(MAX_TOTAL)?),
        ([file], false) => {
            let (name, path) = (context::show(file), cwd.join(file));
            if path.is_dir() {
                return Err(format!("--whole needs a file, but {name} is a folder"));
            }
            let read = context::head(&path, MAX_TOTAL);
            let read = read.ok_or_else(|| format!("{name}: binary, unreadable or not UTF-8"))?;
            (name, read)
        }
        _ => return Err("--whole needs exactly one attached file, as @name or @-".into()),
    };
    if more {
        return Err(format!("{name} is too big for --whole, which takes at most {MAX_TOTAL} bytes"));
    }
    Ok((asked, name, text))
}

/// Sends `question` once per context and joins the replies, without those that are just NONE.
async fn ask_each(client: &Client, question: &str, d: &Defaults, contexts: Vec<String>, what: &str) -> Result<String, String> {
    // The text goes in the system prompt with a single message: too long, that gets an empty reply,
    // an error. With several messages the server would drop some silently.
    let reqs = contexts.iter().map(|c| d.request(question).system_prompt(&with_files(&d.system_prompt, c)));
    let replies = client.chat_many(reqs.collect(), CONCURRENCY).await;
    let failed = replies.iter().filter(|r| r.is_err()).count();
    let mut notes = String::new();
    for (i, reply) in replies.iter().enumerate() {
        match reply {
            Ok(r) if r.text.trim_matches(|c: char| !c.is_alphanumeric()) == "NONE" => {}
            Ok(r) => notes.push_str(&format!("--- part {}\n{}\n", i + 1, r.text.trim())),
            Err(e) => return Err(format!("{failed} of {} {what} failed, so there is no answer: {e}", replies.len())),
        }
    }
    Ok(notes)
}

/// Consecutive pieces of at most `MAX_BYTES`, cut after a line where possible, else between characters.
fn split(mut text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    while !text.is_empty() {
        let end = text.floor_char_boundary(MAX_BYTES);
        let line = if end < text.len() { text[..end].rfind('\n') } else { None };
        let (part, rest) = text.split_at(line.map_or(end, |i| i + 1));
        parts.push(part);
        text = rest;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_everything_and_prefers_line_ends() {
        let long = "é".repeat(MAX_BYTES); // two bytes each, no line ends
        for text in ["".into(), "a\n".repeat(MAX_BYTES), format!("x{long}\nend"), format!("ab\n{long}"), "\n".repeat(MAX_BYTES + 1)] {
            let parts = split(&text);
            assert_eq!(parts.concat(), text);
            assert!(parts.iter().all(|p| !p.is_empty() && p.len() <= MAX_BYTES));
        }
        let text = "0123456789\n".repeat(2000);
        assert!(split(&text).iter().all(|p| p.ends_with('\n')));
        assert_eq!(split(&text).len(), 3);
    }
}
