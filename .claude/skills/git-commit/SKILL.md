---
name: git-commit
description: Draft a short commit message for the current changes, show it to the user for approval, and only commit after an explicit confirmation. Use whenever the user asks to commit, write a commit message, or save changes to git.
allowed-tools: Bash, Read
---

# Git Commit with User Approval

Never stage or commit before the user explicitly approves the draft message.

## 1. Inspect the changes

Run and review:

```bash
git status --short
git diff --stat
git diff              # unstaged content
git diff --cached     # already staged content, if any
```

Note unrelated, accidental, or sensitive changes (e.g. `.env`, credentials, editor/IDE files) and call them out.

## 2. Draft a short commit message

- Subject line in Conventional Commits style: `type: summary` (e.g. `feat:`, `fix:`, `docs:`, `ci:`, `refactor:`), imperative, ≤ 72 characters.
- Optional body: only the key changes, as a short bullet list. Omit it for a single small change.
- End the message with:

```text
Co-Authored-By: Claude Code <noreply@anthropic.com>
```

## 3. Show the draft and wait

Present the message in a code block, then list:

- the files you intend to stage (with `git add <explicit paths>` — avoid `git add -A` unless everything is intended);
- any unrelated or suspicious changes you plan to leave out;
- the target branch ("local only" by default).

Ask the user to confirm or request changes. Do not run `git add`, `git commit`, or `git push` yet.

## 4. Commit only after explicit confirmation

Once the user confirms (e.g. "confirmed", "ok", "yes"):

```bash
git add <approved paths>
git commit -m "$(cat <<'EOF'
<approved message>
EOF
)"
```

If the user asks for wording changes, revise the draft and ask again before committing.

## 5. Push only when asked

- Default is a local commit. Do not push unless the user explicitly asks.
- When asked, push to the current branch's upstream (e.g. `git push origin main`).
- If authentication fails, report the error and stop; never fabricate a successful push.
- Never force-push or rewrite history unless the user explicitly instructs it.

## 6. Report the result

Show the new commit hash and subject with `git log --oneline -1`, and state clearly whether anything was pushed.
