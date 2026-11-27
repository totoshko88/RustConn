# Requirements: Re-run Failed Hosts of a Remote Script

## Introduction
A remote script run over many devices usually ends with a handful of hosts
that failed to connect or errored mid-run. Re-running the whole list to retry
those hosts wastes the most time on exactly the largest runs; the results page
therefore offers a re-run of the not-succeeded hosts alone.

## Requirements

### Requirement 1 — The offer
WHEN a run has finished and at least one host is not succeeded THEN the results
page SHALL offer re-running the not-succeeded hosts with the same script and
the same options.

### Requirement 2 — The subset
WHEN the user confirms the re-run THEN the script SHALL run only on hosts whose
outcome is not `Succeeded` — including hosts that never started — the results
list SHALL be replaced with the re-run's own rows, the counters SHALL restart,
and the existing run confirmation (destructive, listing the hosts) SHALL apply
unchanged.

### Requirement 3 — No offer otherwise
WHEN every host succeeded, or a run is in progress, or the dialog is on the
setup page THEN the offer SHALL NOT appear.

### Requirement 4 — Unchanged behaviour
WHEN a run is started from the setup page THEN it SHALL behave exactly as
before; the feature adds nothing to the first run of a dialog.

## Acceptance Criteria
- [ ] `failed_subset` returns exactly the not-succeeded hosts (unit test, mixed
      outcomes including `NotStarted` and `Succeeded`).
- [ ] The button appears only after `finish()` with a non-zero failure count
      (unit test on the pure gate).
- [ ] POT regenerated, the new string translated in every catalogue,
      `check-po-complete` green.
- [ ] USER_GUIDE documents the offer; CHANGELOG carries the entry.
