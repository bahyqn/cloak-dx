---
name: changelog
description: Generate or update the single project changelog (CHANGELOG.md) for a release or new version. Use when the user says "release version: X", "new version: X", or asks to generate/update the changelog. It diffs the commits since the last recorded release commit, inspects the actual code changes, records the release commit key, and summarizes what changed.
allowed-tools: Bash, Read, Edit, Write
---

# Changelog Generation

There is exactly **one** changelog file for the whole project: `CHANGELOG.md` at the repository root. Never create per-version files or a second log.

The changelog is the project's memory of release boundaries: each entry records the **release commit key** (full SHA) that the next run uses as the diff base.

## Input

The user invokes this skill with one of:

- `release version: X`
- `new version: X`

Both mean: create or update the entry for version `X`.

- Normalize `X`: strip a leading `v`; keep the semantic version (e.g. `1.2.0`).
- `release version: X`: `X` is being released. The target commit is the commit for tag `vX` if that tag exists, otherwise `HEAD` (note it as untagged).
- `new version: X`: `X` is the version currently being prepared. The target commit is `HEAD` at invocation time.
- If the user gives no version, ask for one. If the intent is ambiguous, ask instead of guessing. In particular, if `X` equals the newest version tag but `HEAD` is ahead of that tag, ask whether `X` is the version being recorded (target = tag commit) or the base for a different new version.

## 1. Validate the version and target

Run:

```bash
git status --porcelain
git tag --list "vX"          # also try "v.X" — this repo has a historical typo tag
git log -1 --format='%H %s' HEAD
```

- The changelog describes **committed** history only. If tracked files are modified, warn that uncommitted changes are excluded and suggest committing first (do not include the dirty worktree).
- Compare `X` with the `version` field in `Cargo.toml`; warn on mismatch, but do not edit `Cargo.toml` (version bumping is out of scope).
- If `CHANGELOG.md` exists and `X` is not greater than the newest recorded version, ask for confirmation before adding it (changelog entries are normally ordered newest first).
- Resolve the target SHA exactly once and reuse it: tag commit for `release version` when the tag exists, otherwise `HEAD`.
- If `CHANGELOG.md` already contains version `X`:
  - If its recorded release commit equals the target commit, report "already recorded" and stop unless the user asks to regenerate.
  - Otherwise ask before replacing anything. Never silently rewrite an older entry, because later entries may be diffed from its release commit.

## 2. Determine the base commit

Priority order:

1. **The newest entry in `CHANGELOG.md`** — use its `Release commit` (full SHA). This recorded key is the source of truth.
2. **First run only** (no changelog yet): use the newest version tag reachable from the target:
   ```bash
   git describe --tags --abbrev=0 "$TARGET"
   ```
   Confirm with the user that this is the intended previous release. If there is no tag, use the root commit (`git rev-list --max-parents=0 HEAD`) and say so explicitly.

Validate the range:

```bash
git merge-base --is-ancestor "$BASE" "$TARGET" && echo ancestor
git rev-list --count "$BASE..$TARGET"
```

- Base must be an ancestor of target. If not, stop and ask.
- If there are zero commits (`BASE == TARGET`):
  - On the **first run** (no `CHANGELOG.md` yet), create a baseline entry for the requested version that records the release commit key but has no change sections. This is how the file starts remembering the current release.
  - On later runs, report that there is nothing to record and do not create an empty entry.

## 3. Read the commits and the actual diff

```bash
BASE=<full sha>; TARGET=<full sha>
git log --format='%h%x09%ad%x09%s' --date=short --no-merges "$BASE..$TARGET"
git diff --stat "$BASE..$TARGET"
git diff --name-status "$BASE..$TARGET"
```

If the repository uses merge commits, also inspect `git log --first-parent "$BASE..$TARGET"` so PR titles are not lost.

For every meaningful change:

- **The diff is authoritative; commit messages are only intent.** This repo has vague messages ("feat: push code", "dix: fixed some bugs"). Never trust the subject alone.
- Read the relevant hunks:
  ```bash
  git diff "$BASE..$TARGET" -- <path>
  ```
- If the diff alone is not enough (large refactor, rename, binary, generated file, unclear behavior), look at the code directly:
  ```bash
  Read <current path>
  git show "$BASE:<path>"   # the old version, to compare behavior
  ```
- Map changed paths to modules/pages: `src/services/...`, `src/components/...`, `src/i18n/...`, `src/theme.rs`, `assets/themes/...`, `Cargo.toml`, `.github/...`.
- Include dependency changes when `Cargo.toml`/`Cargo.lock` changed.
- Do not describe a change you have not verified in the diff or code.

## 4. Write the entry

Create the file with this header if it does not exist:

```markdown
# Changelog

All notable changes to this project, grouped by release. Each entry records the release commit key used as the base for the next diff.
```

Insert the new entry **at the top**, directly after the header (newest first). Keep all existing entries untouched. Template:

```markdown
## [X.Y.Z] - YYYY-MM-DD

- **Release commit:** `<full 40-character SHA>`
- **Previous release commit:** `<full 40-character SHA>`
- **Range:** `<base-short>..<target-short>` (N commits)
- **Tag:** `vX.Y.Z` (or `untagged at generation time`)

### Added
- ...

### Changed
- ...

### Fixed
- ...

### Removed
- ...

### Documentation / Tooling
- ...

### Commits
- `<short sha>` <subject>
- ...
```

Rules:

- Omit empty sections.
- For a first-run baseline entry, omit `Previous release commit` and `Range`, and write `Baseline entry: no commit range to review.` instead of change sections.
- Lead with user-visible behavior; group internal refactors, CI, and tooling under Documentation / Tooling and keep them brief.
- Mention affected modules/files for traceability when it helps (`src/services/proxy_core.rs`, `src/components/network.rs`).
- Every bullet must be traceable to a commit or a diff hunk. No speculation, no marketing language.
- Record the **full** release SHA in `Release commit` and `Previous release commit`; short SHAs are fine inside the `Commits` list.
- Use today's date (`date +%F`) for the entry.
- This remains the only changelog file; do not touch `AUDIT.md` or the design docs under `docs/`.

## 5. Verify and report

- Re-read the updated file and confirm the new entry is first and well-formed.
- Check the edit is scoped:
  ```bash
  git diff -- CHANGELOG.md
  git status --short
  ```
- Sanity-check: version matches the input, dates are today, commit count matches `git rev-list --count "$BASE..$TARGET"`, and base/target SHAs in the entry match the values actually used.
- Report to the user: version, base → target, number of commits, main change areas, and the file path.
- Remind the user that the GitHub release body is generated only from this file, so the entry must be committed on the tagged commit before the tag is pushed.
- Do not commit unless the user asks. If they want a commit, offer the `git-commit` skill.
