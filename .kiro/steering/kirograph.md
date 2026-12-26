---
inclusion: always
---

# KiroGraph

A semantic graph of this codebase lives in `.kirograph/`. Prefer its MCP tools over
grep/glob/file reads for anything structural. Full parameter reference and workflows:
steering `kirograph-reference.md` (manual), which also holds the question-to-tool
table (tests a change affects, paths, dead code, cycles, hotspots, architecture).

Typical loop: `kirograph_context` to orient → `kirograph_search` to find a symbol
by name → `kirograph_node` (`detail: "full"`) to read →
`kirograph_callers`/`kirograph_callees` to trace → `kirograph_rename_preview` before editing.

## Known gotchas

- **Tools are gated by flags in `.kirograph/config.json`** (git-ignored, so a fresh
  checkout has none): `enableCodeHealth`, `enableNavigation` and `enableArchitecture`
  expose the tools in `kirograph-reference.md` that are missing from a bare install. All three
  are `true` here. If a tool in the table is missing from the tool list, check the flag
  first; changing one needs an MCP restart. The CLI `kirograph status` via
  `kirograph_exec` gives index health when the MCP server is unavailable. Which flag
  exposes which tool, and the engine choice: `kirograph-reference.md`.
- **Never run `kirograph install` in this checkout.** It is written for a bare project
  and overwrites the hardened sync hooks, this file and the flags. Register the MCP
  server by hand. If it was run, `git checkout` the hook files. Details:
  `kirograph-reference.md`.
- **Embeddings:** a partial model download poisons `~/.kirograph/models/`; the index then
  builds silently without vectors (look for `VectorManager: failed to load embedding
  model` in the `kirograph index` output). Recovery steps: `kirograph-reference.md`.
- `kirograph_context` matches words, not intent, unless embeddings are on: a task text
  like "ConnectionManager create connection" can return local variables named
  `connection`. Name the symbol and use `kirograph_search` / `kirograph_node` for it.
- **"KiroGraph not initialized" is usually a lie.** It also appears when the DB is locked
  (a stale, empty `.kirograph/kirograph.db.lock` directory left by a killed sync) or when
  the MCP server resolved a different project root. Check with
  `kirograph_exec("cd <repo> && kirograph status")`; if it reports a lock and no sync is
  running, remove the empty lock directory and retry.
- **Install and upgrade:** kirograph is built from a git clone, not npm, and the MCP
  server is registered by hand in the git-ignored `.kiro/settings/mcp.json`. Steps:
  `kirograph-reference.md`.
- A sync costs ~3-4 min even with nothing changed (full scan + global resolve) and ~20 min
  after a large branch. It runs on the `Stop` hook, so results appear after the turn ends;
  graph queries fail while it holds the lock.
- The graph can be up to one turn stale. For code you just edited, read the file.
- `kirograph_exec` runs under `/bin/sh`, not bash: no `time` builtin, and `cargo` is not on
  its PATH — use `~/.cargo/bin/cargo`.
