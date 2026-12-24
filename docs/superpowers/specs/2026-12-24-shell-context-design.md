# Context for `$` prompts

Status: approved 2026-12-24.

**Why:** `$` prompts send only the question and OS name, so the model guesses filenames. Suggested commands
should use real paths and need less editing.

**Behavior**
- No `@`: send the current path and the names in that folder (one level, no contents, up to 200). Hidden and
  gitignored files are left out.
- `@word` (at the start of a word): search the folder and subfolders. Exact path first, then glob, then "name
  contains". Hidden and gitignored files need an exact path.
- Send up to 20 matching paths plus the start of each text file, about 8 KB total. Binary files: path only.
  These replace the folder listing.
- Print attached files to stderr (`context: data/sales.csv`).
- No match: warn, leave the text alone (`@angular/cli`). `user@host` is never a file reference.

**Non-goals:** normal prompts, `chat` and `batch` do not change.

**Constraints:** the server returns an empty reply above ~6k tokens. Contents go to an unofficial,
unauthenticated API, so they are sent only for files the user named.

**Approaches**
- `ignore` crate (picked): handles walking, globs and `.gitignore`.
- `git ls-files`: no dependency, but fails outside repos.
- Hand-written walker: would reimplement gitignore rules.
