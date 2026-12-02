# Design: Re-run Failed Hosts

## Alternatives
- Append re-run rows below the previous ones — rejected: duplicated rows and
  counters that mix two runs.
- Persist the run report to disk and re-run from a saved report — rejected:
  scope beyond the request; the request is about the run just finished, and the
  dialog already survives it.
- Re-derive the failed set from the status icons — rejected: icons are text,
  the outcome is the fact; keep it as data.
- Session-scoped `RunSpec` in `RunView` — chosen.

## Changes
- `RunView::run: RefCell<Option<RunSpec>>` — `{ script, options, ids, names,
  file_name }`, stored in `begin_run`, the same values the run consumed.
- `RunView::outcomes: RefCell<Vec<Option<ScriptOutcome>>>` — one per row,
  written by `record_outcome`, cleared with the rows.
- `failed_subset(&RunSpec, &outcomes) -> (Vec<Uuid>, Vec<String>)` — pure,
  every outcome that is not `Succeeded` qualifies; `NotStarted` included.
- `reset_results()` — drops the rows, output, counters and selection.
- A header `rerun_button`, visible after `finish()` when `failed > 0`, wired to
  `failed_subset` → `reset_results` → the existing `confirm_and_start` →
  `begin_run` with the stored script and options.
- `confirm_and_start` takes the script's file name instead of the path — its
  only use of the path was the display name, and a re-run has the name but no
  path.

## Constraints
Session-scoped on purpose: closing the dialog drops the offer — a run report
lives in the dialog, not on disk. One new translatable string
(`Re-run Failed`); typed passwords persist in the dialog, so hosts set to ask
at connect do not re-prompt on a re-run.
