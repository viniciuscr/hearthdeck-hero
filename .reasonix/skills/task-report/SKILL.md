---
name: task-report
description: >
  Shape the final report at the end of a coding task so it is concise and
  scannable: not a terse four-line log and not a long narrative. Use this
  whenever you finish any implementation, fix, refactor, audit, review, or
  handoff, and whenever the user asks for a summary, status, or "what changed".
  Also use it when the user says a report is too long or too short.
---

# task-report

Use this at the end of every coding task. Default to **8–15 lines**. Never a
bare "Done, tests pass" and never a page of file-by-file narration.

## Shape, in order

1. **Outcome** — 1–2 sentences: what is now true, in the user's terms. If the
   work is partial or blocked, lead with `Partial:` or `Blocked:` and the reason.
2. **Changed** — 2–5 bullets grouped by area, one line each. Say what changed,
   not every file. Add a path only when it helps the reader find the thing.
3. **Verified** — 1 line: the checks run and their result. Explicitly name what
   was **not** run.
4. **Next** — 0–2 bullets: real blockers, follow-ups, or a decision the user
   must make. Omit the section when there is nothing.

## Length budget

| Task | Report |
| --- | --- |
| Typo, one-line fix, pure answer | 4–6 lines: Outcome + Verified |
| Normal feature or bug fix | 8–15 lines |
| Audit, migration, multi-area change | 15–25 lines; a compact table may replace bullets |

Twenty-five lines is the ceiling without being asked for detail. When more is
genuinely needed, put the detail in a document and link it.

## Rules

- Do not restate the request, and do not narrate the process ("I first…").
- Prefer numbers to adjectives: "52 tests pass", "3 files", "one behaviour change".
- One bullet is one idea, at most two lines. No nested bullets.
- Do not list every file, test, or command. Mention what proves a claim or helps
  navigation.
- Do not describe code you did not change.
- Never bury a failure, a skipped check, or an unverified claim; put it in
  Outcome or Verified.
- For a review, plan, or explanation, replace Changed with **Findings** and keep
  the same budget.
- Do not repeat the same fact in two sections.
- The budget is a default; expand only when the user asks for detail or the
  decision needs it.

## Template

```md
Outcome: <what now works, or Partial/Blocked + why>.

Changed:
- <area>: <one line>
- <area>: <one line>

Verified: <commands> — <result>. Not run: <…>.

Next:
- <only if real>
```

## Good and bad

Good (normal fix, ~9 lines):

```md
Outcome: console themes now accept an optional Watch page-style hint; a person's
own choice still wins.

Changed:
- Theme hint: `"watchPage": { "style": "poster" }` applies when a theme is taken
  in Watch; Games ignores and strips it.
- Precedence: choosing a style pins it; Reset follows the theme again.
- Docs: `docs/THEMES.md` documents the key and its rules.

Verified: `cargo check`, 52 `fork::watch` tests, i18n coverage, clippy
`-D warnings` — all pass. No screenshot capture here.

Next: reference screenshots for the new styles need a Hyprland session.
```

Bad:

- `Done. Tests pass.` — too terse to review or hand off.
- Ten paragraphs retelling each edit, each file, and each command as it ran —
  the reader cannot find the result.
