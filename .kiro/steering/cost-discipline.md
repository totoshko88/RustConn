---
inclusion: manual
description: "Cost policy: which model tier an agent gets and why, when a hook may spend an agent loop, and how to keep the always-loaded context small. Load with #cost-discipline before adding an agent, a hook, or an always-included steering file."
---

# Cost Discipline

Deliberately `inclusion: manual`. A policy about not paying for tokens you do not
need, carried in every request, would be its own counterexample. Load it when you
are adding an agent, adding a hook, or considering making a steering file
`always`.

Kiro bills per request in credits, fractionally, metered to 0.01, and a complex
request can exceed one credit. Two things therefore cost money: which model runs,
and how many tokens the run has to chew. Everything below follows from that.

## The rule that decides a model tier

**Cheap where a machine checks the answer. Expensive where nothing does.**

Not "cheap where the task looks simple". `rust-quality-check` runs
`scripts/verify.sh` and reports pass/fail per gate — if it claims a pass it did not earn, the
next clippy run contradicts it, so a wrong answer costs one re-run.
`unsafe-reviewer` decides whether a `// SAFETY:` comment is verifiable or merely
decorative; nobody repeats that judgement, so a wrong "✅" is undefined behaviour
in a shipped binary. The second task is not more complicated than the first. It is
unattended.

| Tier | `model_id` | Rate | For |
|------|-----------|------|-----|
| floor | `qwen3-coder-next` | 0.05x | fixed command sequences, machine-verified output |
| | `minimax-m2.1` | 0.15x | |
| | `deepseek-3.2` / `minimax-m2.5` | 0.25x | |
| tool-driven | `claude-haiku-5.5` | 0.06x up to 100K tokens, 0.3x above | MCP/graph navigation, deterministic backends, mechanical merges |
| | `claude-haiku-4.5` | 0.4x | the previous Haiku; nothing pins it now |
| | `glm-5` | 0.5x | |
| default | `auto` | 1.0x | router; picks per request |
| judgement | `claude-sonnet-5.5` | 1.3x | findings a human reads and acts on |
| unattended judgement | `claude-opus-5.5` | 2.0x | a wrong "no issues" ships |

Checked 2026-12-19 against [kiro.dev/docs/models](https://kiro.dev/docs/models/) and
`kiro-cli chat --list-models` (kiro-cli 3.12.1), which lists every ID in this table.
Sonnet 5.5 and Sonnet 5 both cost 1.3x, as Sonnet 4.6 did, and 5.5 is the newer of the two.
Opus 5.5 is 2.0x, *cheaper* than Opus 5 and Opus 4.5 (2.2x).
Haiku 5.5 has been generally available since 2026-11-04. It costs 0.06x for a request
up to 100K tokens and 0.3x above that, so it is cheaper than Haiku 4.5 (0.4x) at any size.
Sonnet 4 reached end of life on 2026-10-14.
Moving to a newer Claude model at the same price, or cheaper, is free.
Moving to a pricier one is a policy change for this table.

Refresh the list — it changes, and it can differ per client and per account:

```bash
kiro-cli chat --list-models --format json
```

Prefer IDs that both the IDE and the CLI offer. `model` is a single string: a
profile cannot list fallback models.

### When a pinned model is unavailable

The [configuration reference](https://kiro.dev/docs/custom-agents/configuration-reference/#model-field)
(read 2026-12-19) says that if the pinned model is unavailable, the first prompt
can fail rather than fall back. Kiro then restores the model that was active
before the pin, and a retry runs on that one. An unavailable or misspelled ID
therefore costs a failed first prompt and then a run on the wrong tier.

[kiro.dev/docs/models](https://kiro.dev/docs/models/) (read 2026-12-19) adds an
account-level **fallback model**. Some models carry a vendor-recommended fallback,
which Kiro uses for refusals only. A fallback the user sets replaces it and also
covers an unavailable model, for that one turn; the next turn goes back to the
selected model. A model that is unavailable and has no fallback set ends the turn
with an error. The setting is made once per account, at
app.kiro.dev/settings/model or with `/model fallback` in kiro-cli, and applies in
every client. API-key sessions cannot set one; on CLI V3 3.10.3 or later they use
the fallbacks the key owner set.

The 2026-10-28 outage took that error path: Sonnet 5.5 was unavailable, no
fallback was set, `rust-implementer` and `config-mapping-reviewer` failed to
start and took workflow steps down with them (commit `3775a1e0`), and the pins
moved to Opus 5.5 at 2.0x until 2026-12-19. The fallback is the maintainer's
setting, outside the repo. Pick one at the same tier or cheaper for each pinned
model: `claude-sonnet-5` for `claude-sonnet-5.5` (1.3x), `claude-haiku-4.5` for
`claude-haiku-5.5`, and `claude-haiku-5.5` for `qwen3-coder-next`. The exception
is `claude-opus-5.5`: its fallback is `claude-opus-5` at 2.2x, because a cheaper
model would put the unattended reviewers below their tier for that turn.
**Unverified:** whether the account fallback applies to a profile's `model:` and
to a workflow step's `modelId`, or only to the model picked in chat; the docs
describe the chat case.

### Workflow steps do not read the profile's `model:`

A workflow step runs on its own `modelId`. If the step does not set one, it takes
the workflow-level `modelId`, then the parent session's model
([workflow authoring](https://kiro.dev/docs/workflows/authoring/), read 2026-12-19).
The profile's `model:` line is not consulted, as far as the docs say. **Contradicted,
not settled:** on 2026-10-28 a retired `model:` pin stopped `config-mapping-reviewer`
and `rust-implementer` from starting *and took workflow steps down with them*
(commit `3775a1e0`), so something in a step does read the profile. Treat the claim
as open until the `usage_summary` credit probe below has been run once on a step.

Observed 2026-10-23: the workflow-creator generated a run in which every step ran
on `claude-opus-5.5` (2.0x). That included the `rust-quality-check` gate (pinned
to 0.05x here) and the reviewers pinned to 1.3x, which put the gate at 40x its tier.

So, when briefing a workflow, either pin `modelId` per step to the tier in the
table below, or say so in the `workflowPrompt`. `rustconn-review.workflow.json`
pins every step since 2026-12-19; until then `review-lean` and `normalise` took
the session model. Its steps follow the profiles' tiers: `review-security`,
`review-uk`, `review-unsafe` and `skeptical` on `claude-opus-5.5`, `review-config`
and `review-lean` on `claude-sonnet-5.5`, `setup` and `normalise` on
`claude-haiku-5.5`.

Workspace `PreToolUse` hooks do fire inside IDE workflow steps: in workflow
`wf_c798f11b89092bd2` (IDE 1.7.54, 2026-12-19) `bash-serialization-guard` blocked a
`sleep 5` in a step session, so the recipe's hook probe was removed.

### Current assignment

| Agent | Model | Why this tier |
|-------|-------|---------------|
| `rust-quality-check` | `qwen3-coder-next` | clippy is the arbiter |
| `kirograph` | `claude-haiku-5.5` | graph answers are deterministic, but tool selection must not be |
| `rust-implementer` | `claude-sonnet-5.5` | clippy, tests, two write guards and the caller's diff read are the arbiters; not the floor, because i18n/`SecretString` slips are silent |
| `security-reviewer` | `claude-opus-5.5` | six mechanical checks, zero arbiters — a missed `SecretString` ships, and nothing re-checks a "no issues" |
| `uk-translation-reviewer` | `claude-opus-5.5` | Ukrainian morphology; only a reader can catch a wrong genitive, and nothing re-checks the verdict |
| `config-mapping-reviewer` | `claude-sonnet-5.5` | a stored-but-unread field compiles and passes clippy; only a reader finds it, but a miss ships as a visibly dead switch, not a silent leak |
| `unsafe-reviewer` | `claude-opus-5.5` | UB is not a re-run; fires only when a `-sys` crate changes |

`scripts/check-ai-docs.sh` fails when a profile's `model:` differs from this
table, so keep one row per profile and the ID in backticks in the second column.

History of this table, so the next change starts from the reasons. On 2026-10-28
`rust-implementer`, `config-mapping-reviewer`, `uk-translation-reviewer` and three
workflow steps moved from Sonnet 5.5 to Opus 5.5 because Sonnet 5.5 failed to
start agents (commits `3775a1e0`, `78781235`, `3604bca4`); `security-reviewer`
had been on Opus 5.5 since 2026-10-23 (`1a184082`). This table kept saying
Sonnet 5.5 for all four. On 2026-12-19 Sonnet 5.5 was Active again and the
maintainer split them: the two with arbiters or a visible failure went back to
Sonnet 5.5; `security-reviewer` and `uk-translation-reviewer` stay on Opus 5.5
by the rule at the top of this file, because nothing re-checks their output.
`kirograph` moved from Haiku 4.5 to Haiku 5.5 the same day, after one probe: the
`kirograph` agent ran the same `kirograph_context` + `kirograph_callers` task on
`resolve_globals_with_ask` on both models. Both called the same three graph tools
with valid arguments and no failed call, and both returned the same definition
(`protocols.rs:101`) and the same 12 callers. Both left out the 11 local-variable
rows the graph lists among the callers; Haiku 5.5 also said why. Credits for the
turn: 0.067 on Haiku 5.5 against 0.201 on Haiku 4.5. One run per model is a small
sample; if tool selection degrades, Haiku 4.5 is the way back.

Built-in agents (`general-task-execution`, `context-gatherer`) have no profile
file, so they cannot carry `model:` and `agent-model-guard` cannot see them —
they run on the session model. That is why the table has local stand-ins.

**A sub-agent's `model:` is read.** Written 2026-10-05 as unverified (session logs
record no model for any `sub_agent_start`, and
[kirodotdev/Kiro#6637](https://github.com/kirodotdev/Kiro/issues/6637) reports the
field is ignored). The 2026-10-28 outage settled the "is it read" half: a retired
pin made `config-mapping-reviewer` and `rust-implementer` fail to start, which a
pin nobody reads cannot do (commit `3775a1e0`). Whether the turn is then *billed*
at the pinned tier is still unmeasured. Probe: give `rust-quality-check` and
`general-task-execution` the same trivial task and compare the turns'
`usage_summary` credits.

## Delegation

| Need | Use | Not |
|------|-----|-----|
| Implement a change in named files | `rust-implementer` | `general-task-execution` |
| Find where/how something works | `kirograph_context`, then `kirograph` agent | `context-gatherer` for anything the graph answers |
| Run the quality gate | `rust-quality-check`, **once** per change, by the caller | a gate run inside each delegate |
| Judgement nothing re-checks | the reviewer profiles above | a generic agent |

Measured in the 0.23 release turn (802 credits, 224 min): ten
`general-task-execution` delegates made 1 077 tool calls, started cargo/verify
44 times between them and spent ~94 calls checking whether a run had finished.
Rules that follow:

- A delegate compiles what it touched (`cargo check -p <crate>`) and stops. The
  caller runs `verify.sh` once for the combined change.
- Long runs are detached with a `.rc` sentinel (`shell-environment.md`), and a
  delegate never waits on one in a loop.
- Give a delegate the file list and the expected result, so it does not spend
  its first calls rediscovering them.

Note what this is: a **reallocation**, not a saving. Two frequently-invoked agents
got cheaper, three audit agents got more expensive than the 1.0x default. That is
the intended shape — routine work should be cheap so that unattended judgement can
afford to be expensive.

The main agent is not on this table on purpose. Choosing a cheap model for the
session that plans and writes code is a false economy: the interlocking rules here
(crate boundaries, `i18n()`, `SecretString`, no `unwrap()`, `ponytail` markers) are
violated quietly, and only two of them are hook-enforced. The cost of a missed
i18n wrap is a review cycle, not credits.

## Hooks: an agent action is a purchase

Documented, and the sharpest lever in this repo:

- **Shell Command actions do not consume credits** — they run locally, no LLM.
- **Agent Prompt actions do** — each one starts a new agent loop.

So: **an agent action is only for a decision. A check is a script.**

The failure mode this repo actually hit: `post-session-diagnostics` was an agent
action on `Stop`. `Stop` fires at the end of *every* turn, including turns that
only answered a question. On 2026-09-06 it ran five times in one session, each
time reporting 29 `.rs` files the agent had never touched, each time ending in a
`getDiagnostics` call that does not exist outside the IDE. Five agent loops for
five wrong answers.

Two patterns came out of fixing it, and both are reusable:

**Attribute by journal, not by inference.** `edit-journal.sh` records paths as
write tools are called. Comparing content hashes against a session-start baseline
answers "did anything change this file?", which is a different question and is
wrong whenever the IDE, a second session, or one of our own hooks touches the
tree. Any hook that needs "what did the agent change" reads
`target/.kiro-session-edits`.

The same journal is why `core-rules.md` forbids `git add -A`. On 2026-09-06 this
checkout held 47 dirty files, 29 of them `.rs`, none of them the running agent's —
the IDE was open on the same tree and something else committed mid-session (`HEAD`
moved under us). A blanket stage in that state turns "commit my feature" into
"commit someone else's half-finished work". The journal is the only list that is
actually the agent's.

**Free delivery via the report channel.** A command hook's stdout is forwarded
only on `SessionStart`, `UserPromptSubmit` and `PreToolUse` — on `Stop` and
`PostFileSave` it is discarded. `PostToolUse` is the exception since IDE 1.7.25:
a JSON `{"decision":"block","reason":…}` or `hookSpecificOutput.additionalContext`
reaches the agent beside the tool result, in the same turn
([hook types](https://kiro.dev/docs/hooks/types/)). `translation-sync-post-tool`
pilots that for agent writes (`hooks-map.md`); the rest of this paragraph is
still how every other producer delivers. So a `Stop` or `PostFileSave` hook computes for
free and appends a paragraph to `target/.kiro-session-report`; the
`UserPromptSubmit` flush hook prints it on the next turn, which was going to
happen anyway. One turn late, zero credits. Producers append, flush is the sole
consumer and deletes. Adding a producer needs no coordination.

**Batch a review; do not repeat it per file.** Three reviews used to fire on
`PostFileSave` — one agent loop per saved file, each seeing one file in isolation,
and in `uk.po`'s case also after every `msgmerge` that rewrote the catalogue
without changing a single translation. They now fire once, at `git commit`, via
`commit-review-gate`, driven by the journal.

**Ask when you cannot verify.** A `PreToolUse` hook can return
`{"hookSpecificOutput":{"permissionDecision":"ask", …}}`. That is the honest
mechanism when the guard cannot observe whether an obligation was met — the
review gate cannot know a reviewer already ran. Reserve `exit 2` for invariants a
script can actually confirm, as `crate-boundary-guard` and
`release-manual-only-guard` do.

## Context: the always-loaded tax

Every `inclusion: always` steering file is paid on every request, in every
session. Under a workflow that opens fresh verification sessions on an expensive
model, it is paid again per session and again per request inside it.

Before making a file `always`, or before adding to one, ask whether the text is an
**invariant** or an **explanation**. Invariants belong in the always set;
measurements, war stories and worked examples belong in a `manual` companion, and
are more useful there because you read them when you need them.

Same principle for a fresh session on an expensive model: it should not spend its
first thousand tokens rediscovering what changed. `scripts/change-inventory.sh`
writes a deterministic inventory — diff stat, touched crates, affected tests — so
the expensive model opens one file and starts judging. Preparing that inventory
costs no LLM at all.

And prefer a local answer over a model answer wherever one exists: KiroGraph is a
SQLite query, not an inference. `kirograph_context` before dispatching an
exploration sub-agent, always.

## What this does not license

Cost is never a reason to weaken the Definition of Done. Do not drop a test,
silence a lint, skip an `i18n()` wrap or leave a changelog entry unwritten to make
a turn cheaper. Those all move the cost to a later session that has lost the
context, which is the most expensive place to put it.
