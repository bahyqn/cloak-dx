---
name: code-audit
description: Audit and optimize this project's architecture without breaking functionality. Read llms.txt and the design docs under docs/design/ first, map the architecture, identify optimizations, then refactor exactly one module at a time with full tests and clippy clean after every module before starting the next. Use when the user asks for a code audit, architecture optimization, structural refactor, or cleanup of this project.
allowed-tools: Bash, Read, Edit, Write
---

# Code Audit and Architecture Optimization

This is a behavior-preserving refactoring workflow. The goal is a cleaner architecture with identical runtime behavior, verified by the existing test suite.

## Non-negotiable rules

0. **Ask before starting.** Before executing any phase of this skill, ask the user whether to delete all contents of `AUDIT.md` first, and wait for an explicit answer. If they say yes, clear the file before Phase 1; if they say no, keep it as the previous-audit reference in Phase 1.
1. **Understand before changing.** Never edit code before Phase 2 is complete.
2. **Preserve behavior.** Refactor only. No new features, no changed defaults, no altered UI behavior, no changed public contracts unless the user explicitly asks for it. Anything that would change observable behavior is a finding to report, not a change to make silently.
3. **One module at a time.** A module must build, pass clippy, and pass the full test suite before the next module is touched. A module may take several small steps; each step must leave the tree compiling.
4. **Multi-module changes are split, never batched.** If an optimization requires touching several modules, change the owning/foundation module first, run the full gate, then change each dependent module one by one, running the full gate after each.
5. **A red tree blocks everything.** If a step fails, fix it or revert to the last green state before continuing. Never leave the tree broken and start another module.
6. **Tests are evidence, not obstacles.** Never delete tests, add `#[ignore]`, weaken assertions, or change tests to match new behavior just to get green.
7. **No report without permission.** Only generate the optimization report after the user explicitly agrees (Phase 5).

---

## Phase 1 — Learn the project (read-only)

Read these in full, in this order:

1. `llms.txt` — engineering rules and refactoring constraints (single source of truth for UI/theme/data-decoupling rules).
2. `docs/design/` — the actual implemented behavior, split into system docs, service docs (`docs/design/services/`) and page docs (`docs/design/pages/`). Read `docs/design/README.md` for the index, then the system docs, the service docs, and the page docs. Pay special attention to:
   - the overview, process model, data directory, and page structure
   - per-feature flows (core lifecycle, hot switching, network tests, speed tests, settings)
   - the "Key code index" module ownership table
3. `AGENTS.md` — Dioxus 0.7 conventions.
4. `AUDIT.md`, if present — previous audit decisions and items already resolved; do not redo or contradict them without reason.
5. `.github/copilot-instructions.md` — additional architecture rules.

Then map the real code (do not trust the docs blindly; verify):

```bash
find src -type f -name '*.rs' | sort
sed -n '1,120p' src/main.rs
sed -n '1,160p' src/app.rs
cat src/services/mod.rs src/components/mod.rs src/i18n/mod.rs
cat Cargo.toml
```

Produce a working architecture map with:

- **Layers**: `main`/`app` → components (UI) → i18n/theme → services → SQLite / child proxy cores / HTTP / OS integration.
- **Module dependency edges**: which modules call which; which items are `pub`, `pub(crate)`, private.
- **State ownership**: signals/context in `app.rs` and components; persisted settings; DB tables; runtime files.
- **Public contracts**: service structs/functions consumed by other modules.
- **Tests**: where they live (`#[cfg(test)]` inline; there is no `tests/` directory) and the current passing count.
- **Known cross-cutting constraints**: no monolithic files, theme values only in `theme.rs`, copy only via `i18n`, UI/data decoupling, external subscription conversion, separated app/core logs, async benchmark engine.

Record a **baseline** before any edit:

```bash
git status --short
cargo test          # note the total number of passing tests
cargo clippy --all-targets -- -D warnings
```

If the baseline is already red, stop and report it instead of refactoring.

---

## Phase 2 — Find optimization opportunities (read-only)

Audit every module against these dimensions:

- **Robustness**: panics/`unwrap`/`expect` on runtime paths, swallowed errors, blocking I/O on the UI or async runtime, child-process/temp-file leaks, unbounded buffers, races.
- **Architecture**: UI calling service internals or services importing UI types, duplicated config generation or duplicated logic, oversized files/functions, engine-specific behavior leaking into generic code, scattered state ownership, hardcoded paths/ports/keys.
- **Project rules**: hardcoded theme colors outside `theme.rs`, hardcoded user-facing strings bypassing `i18n`, single-file monoliths, local subscription-conversion logic.
- **Performance**: repeated DB opens/queries, unnecessary clones, work repeated per render, blocking work in components.
- **Testability**: logic trapped inside `#[component]` functions, parsers/generators/validators lacking unit tests.

For each candidate record:

```text
Module:      src/services/foo.rs
Problem:     what is wrong and why it matters
Change:      the specific refactor
Risk:        low / medium / high (behavior-preservation risk)
Verify with: existing tests + any new unit tests
```

Discard or defer any item that cannot be done behavior-preservingly. Split large items into steps.

Then produce an ordered **module plan**:

- Foundation/shared modules first (settings structures, DB, shared types/utilities), then services, then UI/i18n/theme. Within that, low-risk and high-value first.
- One line per module, each with its step count and the gate that must pass at the end.
- Explicitly list multi-module items and the order in which their modules will be changed.

Present the plan to the user and wait for confirmation before editing, unless the user already gave an explicit go-ahead (e.g. "直接开始", "go ahead"). When confirming, summarize findings briefly; do not dump the whole plan.

---

## Phase 3 — Optimize module by module

Process exactly one module at a time.

### 3.1 Module baseline

- Re-read the module and its tests.
- Find all call sites and dependents:

```bash
grep -rn "module_name" src --include='*.rs'
```

- List the behavior contracts that must not change (public functions, persisted formats, ports, file paths, log text, UI copy keys).

### 3.2 Iterate in small steps

After **every** step:

```bash
cargo fmt
cargo check
cargo clippy --all-targets -- -D warnings
cargo test <affected_filter>   # affected area
```

If a change touches shared code, run the full suite instead of a filter. Fix failures immediately; do not proceed with a red tree.

Rules:

- Keep changes inside the current module. If a call-site change is unavoidable, update call sites in the same step and run the full gate.
- Do not reformat unrelated files; `git diff` must show only work belonging to the current module.
- If an intended change turns out to require behavior changes, stop and ask the user.

### 3.3 Module completion gate

All of these must hold before the next module starts:

```bash
cargo fmt --check
cargo build
cargo clippy --all-targets -- -D warnings
cargo test
git diff --stat
```

- Full suite passes and the test count is **greater than or equal to the baseline**; no new `#[ignore]`.
- Clippy and formatting are clean.
- `git diff --stat` contains no unintended files or unrelated modules.
- No leftover `dbg!`, `println!` debugging, or `TODO` markers added by the refactor.
- For UI-facing modules, smoke-check with `dx build` when practical; launch the app only when the change is visible and the user allows it.

Then update the plan status and proceed to the next module.

### 3.4 If a module cannot be made green

- Revert that module's changes to the last green state (targeted `git checkout -- <paths>` or reverse the patch). Do not use destructive repository-wide resets.
- Report the blocker and propose an alternative or defer the item.
- Never carry a partial module into the next one.

Do not commit unless the user asks. At each green module gate you may recommend a checkpoint commit and offer to run the `git-commit` skill; wait for approval.

---

## Phase 4 — Final verification

After the last planned module:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
git diff --stat
```

Also verify: test count vs baseline, no ignored tests, no unintended modules changed, and that the design docs under `docs/design/` and `llms.txt` still describe reality (update the owning document if structure or behavior documentation changed; docs stay in English per `llms.txt` §0).

Summarize per-module results in chat only. Do not write a report file yet.

---

## Phase 5 — Report, only with approval

After optimization is complete, **ask the user first**:

> 优化已完成。是否生成优化报告？

- If the user declines, stop. Do not write any report file.
- If the user agrees, ask where it should go: append to the existing `AUDIT.md`, or create a new dated file (recommended: `AUDIT-<YYYY-MM-DD>.md` to preserve the existing log).
- Only then write it.

The report contains:

- Audit date, baseline (test count, clippy state) and final state.
- Architecture map before/after, and the module order actually followed.
- Per module: problem, change, files/lines, and verification evidence (tests, clippy, build).
- Behavior-preservation statement: what was intentionally left unchanged.
- Remaining findings, deferred items, and residual risks.
- Documentation updates made.

---

## Project-specific guardrails

- **Dioxus 0.7 only**: use `use_signal`/`use_memo`/`use_resource`/`use_context`; no `cx`, `Scope`, or `use_state`.
- **Respect visibility**: `xray_config`, `system_proxy`, `sing_box_config` are private service modules; do not widen their API without need.
- **i18n and theme isolation**: user-facing strings belong in `src/i18n/`, visual tokens in `src/theme.rs`; treating hardcoded values there as audit findings, not "fixing" them by moving behavior.
- **Engine symmetry**: a change to the Xray path must be checked against the sing-box path; handle them as separate modules/steps, with tests after each.
- **Don't touch generated/build artifacts** (`target/`, runtime files under the user data directory).
- **Language**: interact in the user's language; keep code, comments, and committed docs in English.
