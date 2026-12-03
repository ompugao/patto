# Patto syntax reference

Checked against the grammar in `src/patto.pest` and the parser in `src/parser/` (patto v0.8.0).

## Lines and nesting

- Each line is one item. A line indented with tabs is a child of the closest line above it with one tab less.
- Indent with **tab characters only**. Leading spaces are plain text, not indentation.
- A child may be at most **one** tab deeper than the previous non-empty line. Jumping two levels is a parse error.
- Blank lines are allowed anywhere and do not end a nesting level.

```patto
Project kickoff
	Attendees
		[Alice], [Bob]
	Decisions
		Use [Rust] for the core
```

## Inline decorations

Write the symbols, then **a space**, then the text, all inside `[...]`.

| Syntax | Result |
| --- | --- |
| `[* text]` | bold |
| `[** text]`, `[*** text]` | bold and larger (use for headings) |
| `[/ text]` | italic |
| `[_ text]` | underline |
| `[- text]` | strike-through |
| `[*/ text]` | symbols combine |
| `` [` code `] `` | inline code; may contain `[` and `]` |
| `[$ x^2 $]` | inline math (LaTeX) |
| `-----` | horizontal line (5 or more dashes, alone on the line) |

Decorations can contain links, code and math: `[* see [other note] and [` x `]]`.

## Links

| Syntax | Meaning |
| --- | --- |
| `[note name]` | link to `note name.pn` in the workspace root. Spaces and CJK are fine |
| `[folder/note name]` | link to `folder/note name.pn`; the path is always relative to the workspace root, also from notes in subfolders |
| `[note name#anchor]` | link to an anchored line in that note |
| `[#anchor]` | link to an anchored line in this note |
| `[https://example.com]` | URL |
| `[https://example.com Title]` or `[Title https://example.com]` | URL with a title |
| `[mailto:a@example.com Name]` | mail link |
| `[./docs/spec.pdf Spec]` | local file; path must start with `./` or `../` and have an extension |

Write URLs in brackets so they become links.

## Anchors

Mark a line so it can be linked to:

```patto
Release checklist #release
Release checklist {@anchor release}
```

`#name` must be at the **end** of the line (only `{@...}` properties or other anchors may follow it).

## Tasks

A task is a line with a `{@task ...}` property, placed at the end of the line:

```patto
Buy milk {@task status=todo}
Write report {@task status=doing due=2026-12-31 scheduled=2026-12-28}
Meeting prep {@task status=todo due=2026-12-05T10:00}
Send invoice {@task status=done completed_at=2026-12-01}
Old idea {@task status=archived archived_at=2026-11-20}
```

| Key | Values |
| --- | --- |
| `status` | `todo`, `doing`, `paused`, `done`, `archived` (`archived` = dropped). Unknown values are read as `todo` |
| `due` | hard deadline, `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM` |
| `scheduled` | soft start date, same format |
| `completed_at` | date the task became `done` |
| `archived_at` | date the task became `archived` |
| `started_at` | when the current `doing` period started; remove it when the task is `done` |
| `time_spent` | total time, like `1h30m`, `2h`, `45m` |

Property values are written **without quotes and without spaces**. Allowed characters: letters, digits, CJK, `-`, `/`, `:`, `_`.

Only `task` and `anchor` are known properties. Other `{@name ...}` properties are parsed but ignored.

## Blocks

A block starts with a command line. Its body is the following lines indented **one tab deeper** than the command line. The block ends at the first non-empty line that is not indented that deep. The command line holds only the command (and optionally a trailing `#anchor` or `{@...}`).

```patto
[@code python]
	def f(x):
		return x * 2

[@math]
	\int_0^1 x^2 \, dx = \frac{1}{3}

[@quote]
	Quoted text, may contain [links] and [* decorations].
	[@quote]
		A nested quote.

[@table caption="Comparison"]
	Feature	Markdown	Patto
	Nesting	Mixed	Tabs
```

- `[@code lang]`: the body is raw text. Brackets and `#` are free inside it.
- `[@table]`: cells are separated by **tab characters**. The first row is the header. Cells may contain inline syntax. The caption is optional.
- Blocks can be nested under any line; indent the command line and the body accordingly.

## Images and embeds

```patto
[@img https://example.com/a.png "Alt text"]
[@img ./assets/diagram.png "Diagram"]
[@embed https://www.youtube.com/watch?v=xxxx Intro video]
[@embed ./paper.pdf Paper]
```

Local paths must start with `./` or `../`. Use `[@embed]` for videos, posts, slides and local PDFs, and `[@img]` for images.

## Silent mistakes

These pass the syntax checker but do not mean what was intended. Check for them by hand.

| Wrong | What happens | Write instead |
| --- | --- | --- |
| `[*bold]` (no space) | link to a note named `*bold` | `[* bold]` |
| `arr[0]`, `[TODO]` in prose | becomes a link to note `0` / `TODO` | `` [` arr[0] `] `` |
| `[@img a.png]` | link to a note named `@img a.png` | `[@img ./a.png]` |
| leading spaces | plain text, no nesting | tabs |
| `[@code sh] run this` | the text after the command is dropped | put the text on its own line |
| `{@task status=todo due=next week}` | due date is not understood | `due=2026-12-10` |
| `# Heading`, `- item`, `**bold**` | shown literally | `[** Heading]`, a plain (nested) line, `[* bold]` |

## Parse errors

The checker reports these:

- an unbalanced `[` or `]` in text (`foo [bar`, `a ] b`); balanced pairs become links instead (see above)
- `[]` and `[[x]]`
- `{@` that is not a complete property (`{@ broken`)
- quoted property values (`due="2026-12-31"`)
- `#word` followed by more text, like `see issue #12 later`; write `see issue 12 later` or `` see issue [` #12 `] later ``
- indentation that jumps more than one level

Curly braces without `@` (`{like this}`) are fine.
