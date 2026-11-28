---
inclusion: always
---

# KiroGraph

A semantic graph of this codebase lives in `.kirograph/`. Prefer its MCP tools over
grep/glob/file reads for anything structural. Full parameter reference and workflows:
steering `kirograph-reference.md` (manual).

| Question | Tool |
|----------|------|
| Where do I start on this task? | `kirograph_context` |
| Find a symbol by name | `kirograph_search` |
| What is this symbol / show its code | `kirograph_node` (`detail: "full"`) |
| Who calls X? / What does X call? | `kirograph_callers` / `kirograph_callees` |
| What breaks if I rename or change X? | `kirograph_rename_preview` |
| Which tests cover my changed files? | `kirograph_affected` |
| How are X and Y connected? | `kirograph_path` |
| What implements this trait? | `kirograph_type_hierarchy` |
| What is the public API of this module? | `kirograph_module_api` |
| Which code is never called? | `kirograph_dead_code` |
| Import cycles? | `kirograph_circular_deps` |
| Most critical symbols? | `kirograph_hotspots` |
| Unexpected cross-crate coupling? | `kirograph_surprising` |
| Packages, layers, coupling? | `kirograph_architecture`, `kirograph_coupling`, `kirograph_package` |

Typical loop: `kirograph_context` to orient → `kirograph_node` to read →
`kirograph_callers`/`kirograph_callees` to trace → `kirograph_rename_preview` before editing.

## Known gotchas

- **Tools are gated by flags in `.kirograph/config.json`** (git-ignored, so a fresh
  checkout has none): `enableCodeHealth` exposes `rename_preview`, `affected`, `path`,
  `type_hierarchy`, `module_api`, `dead_code`, `circular_deps`, `hotspots`, `surprising`;
  `enableNavigation` exposes `status`, `files`, `impact`; `enableArchitecture` exposes
  `architecture`, `coupling`, `package`. Both are `true` here since 2026-11-27, with
  `enableEmbeddings` and crate `architectureLayers`. The semantic engine is `typesense`
  (what `kirograph install` picked): it runs its own server process
  (`~/.kirograph/bin/typesense-server-*`, data under `.kirograph/`, ~800 MB). `cosine` or
  `turboquant` give the same search for ~17k symbols with no process, but switching
  needs `kirograph index --force` again.
  Before 1.6 the defaults hid these, which is why this file once called `impact` and
  `files` nonexistent. If a tool in the table is missing from the tool list, check the
  flag first; changing one needs an MCP restart. The CLI `kirograph status` via
  `kirograph_exec` gives index health when the MCP server is unavailable.
- **Never run `kirograph install` in this checkout.** It is written for a bare project
  and, on 2026-11-28, it deleted `kirograph-mark-dirty-on-create`, `-on-save` and
  `kirograph-sync-on-delete`, replaced the hardened `kirograph-sync-if-dirty` with a bare
  `kirograph sync --background` (no lock check, no log, and `kirograph` is not on the hooks'
  PATH), rewrote this file from its template, added a second `kirograph` agent next to
  `agents/kirograph.md`, switched `enableArchitecture` off and changed the engine. Register
  the MCP server by hand (above). `git checkout` the listed files if it was run. What it
  did add and what stays: the manual workflow files `kirograph-review|debug|refactor|onboard.md`
  (`/kirograph-review` etc.).
- **Embeddings need the whole model, and a partial download poisons the cache.**
  `enableEmbeddings` makes kirograph fetch `nomic-embed-text-v1.5` into
  `~/.kirograph/models/`; the fp32 `onnx/model.onnx` is 547 MB (the "~130 MB" in its
  docs is the quantized file). If that download aborts (`TypeError: terminated`) it
  leaves `config.json` and the tokenizer behind, and the next run sees the folder,
  turns remote access off and fails with "file was not found locally" — the index
  still builds, silently without vectors. Fix: move `~/.kirograph/models/nomic-ai`
  away and retry, or `curl --continue-at -` the file into `onnx/` and compare its
  `shasum -a 256` with the `x-linked-etag` header. The line to look for in the
  `kirograph index` output is `VectorManager: failed to load embedding model`.
- `kirograph_context` matches words, not intent, unless embeddings are on: a task text
  like "ConnectionManager create connection" can return local variables named
  `connection`. Name the symbol and use `kirograph_search` / `kirograph_node` for it.
- **"KiroGraph not initialized" is usually a lie.** It also appears when the DB is locked
  (a stale, empty `.kirograph/kirograph.db.lock` directory left by a killed sync) or when
  the MCP server resolved a different project root. Check with
  `kirograph_exec("cd <repo> && kirograph status")`; if it reports a lock and no sync is
  running, remove the empty lock directory and retry.
- **Install and upgrade.** Built from a git clone (`~/Documents/kirograph`), not npm.
  `~/.local/bin/kirograph` is a symlink to its `dist/bin/kirograph.js` (fnm's PATH is
  absent in the hooks' shell, so the symlink is what lets them find it). To upgrade:
  `git fetch --tags && git checkout v<x.y.z> && npm install && npm run build` (`npm ci`
  fails when upstream's lock file is out of sync). The MCP server is registered by hand
  in the git-ignored `.kiro/settings/mcp.json`: `kirograph serve --mcp --path <repo>`,
  command given as the absolute symlink path. Restart the IDE after an upgrade.
- A sync costs ~3-4 min even with nothing changed (full scan + global resolve) and ~20 min
  after a large branch. It runs on the `Stop` hook, so results appear after the turn ends;
  graph queries fail while it holds the lock.
- The graph can be up to one turn stale. For code you just edited, read the file.
- `kirograph_exec` runs under `/bin/sh`, not bash: no `time` builtin, and `cargo` is not on
  its PATH — use `~/.cargo/bin/cargo`.
