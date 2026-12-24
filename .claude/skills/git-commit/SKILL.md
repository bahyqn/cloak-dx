---
name: git-commit
description: Draft a short commit message for the current changes, show it to the user for approval before committing (default), or commit directly when the user invokes the direct commit command (d-c / c-n). Use whenever the user asks to commit, write a commit message, or save changes to git.
allowed-tools: Bash, Read
---

# Git Commit

Supports two modes depending on the user's command:

- **Confirm mode (default):** triggered by `commit`, `draft commit`, or general commit requests. Shows the draft message and file list, and waits for explicit approval before staging or committing.
- **Direct mode:** triggered by `d-c` or `c-n`. Drafts the message, stages intended changes (skipping unrelated/sensitive files), and commits immediately without waiting for approval.

## 1. Inspect the changes

Run and review:

```bash
git status --short
git diff --stat
git diff              # unstaged content
git diff --cached     # already staged content, if any
```

Note unrelated, accidental, or sensitive changes (e.g. `.env`, credentials, editor/IDE files) and call them out. Never stage sensitive or obviously unrelated files in either mode.

## 2. Draft a short commit message

- Subject line in Conventional Commits style: `type: summary` (e.g. `feat:`, `fix:`, `docs:`, `ci:`, `refactor:`), imperative, ≤ 72 characters.
- Optional body: only the key changes, as a short bullet list. Omit it for a single small change.
- End the message with:

```text
Co-Authored-By: Claude Code <noreply@anthropic.com>
```

## 3. Execute based on mode

### A. Confirm mode (default: `commit` / `draft commit`)

Do not run `git add`, `git commit`, or `git push` yet.

Present the message in a code block, then list:

- the files you intend to stage (with `git add <explicit paths>` — avoid `git add -A` unless everything is intended);
- any unrelated or suspicious changes you plan to leave out;
- the target branch ("local only" by default).

Ask the user to confirm or request changes. Once confirmed (e.g. "confirmed", "ok", "yes"), proceed to commit:

```bash
git add <approved paths>
git commit -m "$(cat <<'EOF'
<approved message>
EOF
)"
```

If the user asks for wording changes, revise the draft and ask again before committing.

### B. Direct mode (`d-c` / `c-n`)

Skip the approval prompt and commit immediately using only explicit, intended paths (still excluding sensitive files like `.env` or credentials):

```bash
git add <intended paths>
git commit -m "$(cat <<'EOF'
<drafted message>
EOF
)"
```

If sensitive or suspicious files are detected, leave them unstaged and warn the user in the final report.

## 4. Push only when asked

- Default is a local commit. Do not push unless the user explicitly asks.
- When asked, push to the current branch's upstream (e.g. `git push origin main`).
- If authentication fails, report the error and stop; never fabricate a successful push.
- Never force-push or rewrite history unless the user explicitly instructs it.

## 5. Report the result

Show the new commit hash and subject with `git log --oneline -1`, list any files left unstaged, and state clearly whether anything was pushed.
