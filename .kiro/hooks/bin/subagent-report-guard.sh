#!/usr/bin/env bash
# SubagentStop: send rust-implementer back once when its final reply names none
# of the files it wrote.
#
# The parent agent trusts a delegated edit from the reply alone, and a reply such
# as "Done, all green" hides which files moved and what was checked. The edit
# journal (target/.kiro-session-edits) records what was actually written, so the
# check is deterministic: if the journal holds paths and the reply mentions none
# of their basenames, the subagent gets one more turn with the instruction below.
#
# Blocks at most once per agent_id (marker in target/.kiro-subagent-reported), so a reply that stays
# vague returns to the parent instead of looping. Skips when the journal is empty
# (read-only run) or the journal also holds edits from outside this subagent,
# which it cannot tell apart; in a shared checkout the guard errs toward silence.
# Fails open. Hook protocol: SubagentStop, kiro.dev/docs/hooks/types.
set -uo pipefail
trap 'exit 0' ERR
command -v jq >/dev/null 2>&1 || exit 0

payload=$(cat)
msg=$(printf '%s' "$payload" | jq -r '.last_assistant_message // ""')
id=$(printf '%s' "$payload" | jq -r '.agent_id // ""')
[ -n "$id" ] || exit 0

repo=$(git rev-parse --show-toplevel 2>/dev/null) || exit 0
cd "$repo" 2>/dev/null || exit 0
journal=${KIRO_EDIT_JOURNAL:-target/.kiro-session-edits}
[ -s "$journal" ] || exit 0

marker_dir=${KIRO_SUBAGENT_MARKERS:-target/.kiro-subagent-reported}
marker="$marker_dir/$(printf '%s' "$id" | tr -c 'A-Za-z0-9_-' '_')"
[ -e "$marker" ] && exit 0

while IFS= read -r path; do
    [ -n "$path" ] || continue
    case "$msg" in *"$(basename "$path")"*) exit 0 ;; esac
done <"$journal"

mkdir -p "$marker_dir" 2>/dev/null && : >"$marker" 2>/dev/null
printf '%s\n' 'Your reply names none of the files you wrote. Reply again with: (1) every file you changed, one line each; (2) the exact command you ran to verify and its result, or "not run"; (3) anything you left undone.' >&2
exit 1
