---
name: patto-note-taking
description: Write, append to, and edit notes in the Patto Note format (.pn files): outlines, meeting notes, daily logs, research notes, and tasks with {@task}. Use this skill when the user asks to take notes, write or update a .pn file, record tasks or TODOs in patto, or turn text into a patto note.
argument-hint: "[NOTE-FILE] [what to write]"
allowed-tools: Read, Edit, Write, Bash(patto-syntax-checker *), Bash(patto-query *)
---

# Patto note taking

Patto is a line-oriented outline format. A note is one `.pn` file. Its name is its path from the workspace root without `.pn` (`ideas`, `projects/kickoff`); other notes link to it with `[name]`.

Read [references/syntax.md](references/syntax.md) before writing. It lists the syntax the parser accepts and the mistakes that silently change meaning.

## Workflow

1. **Find the note.**
   - If the user names a note, open `<name>.pn` under the workspace root (the top folder of the notes; it may have subfolders).
   - Read the existing note first. Keep its structure, style and language. Append under the matching heading line instead of creating a new top-level section when one fits.
   - Before linking to another note, check which notes exist (`find . -name '*.pn'` from the root) and reuse the exact name, including its folder. A link to a missing note is allowed; it is a placeholder for a future note.
2. **Write the content.**
   - One idea per line. Nest details with **tab characters** (never spaces).
   - Top-level lines act as headings. Make them stand out with `[** Heading]` or `[* Heading]` when the note is long.
   - Link concepts, people and projects with `[note name]` so that back links work.
   - Tasks: `description {@task status=todo due=YYYY-MM-DD}`. Put the property at the end of the line.
   - Do not use Markdown (`#` headings, `-` / `*` bullets, `**bold**`, fenced code). Convert it as described in the reference.
3. **Validate.** Run the checker on the whole file after every write:
   ```sh
   patto-syntax-checker NOTE.pn
   ```
   Exit code 0 means valid. On errors, read the reported line and column, fix, and run it again until it passes.
   - The checker reads stdin when no file is given: `printf '%s\n' "$TEXT" | patto-syntax-checker`.
   - If `patto-syntax-checker` is not installed, but you are inside the patto source tree, use `cargo run -q --bin patto-syntax-checker -- NOTE.pn`. Otherwise tell the user it is missing (`cargo install patto`), and check the "Silent mistakes" list in the reference by hand.
   - The checker only finds parse errors and broken indentation. It does not catch the "Silent mistakes" in the reference, so check those yourself too.
4. **Report** what you added or changed, in one or two lines.

## Task operations with patto-query

When `patto-query` is installed, prefer it for task changes, because it records timestamps (`completed_at`, `started_at`, `time_spent`, `archived_at`) the same way the editor does:

```sh
patto-query capture --file NOTE.pn "text"                        # append a line
patto-query capture --file NOTE.pn --task --due 2026-12-31 "text" # append a task
patto-query set-status --file NOTE.pn --line 12 done             # todo|doing|paused|done|archived
patto-query tasks --root . --done today                          # list open tasks as JSON
patto-query links --root . NOTE.pn                               # back links as JSON
```

Without `patto-query`, edit the `{@task ...}` property by hand. When marking a task done, set `status=done`, add `completed_at=<today>`, and remove `started_at=` if present.
