# GitHub Workflow — RustConn

Working with GitHub through the `gh` CLI (installed and authenticated; see
`.kiro/steering/shell-environment.md`). The power used to start the archived
`@modelcontextprotocol/server-github`; it was removed on 2026-12-19 because it gets
no security updates and held a `GITHUB_TOKEN`, while `gh` covers every call below.

Multiline text never goes inline: write the body to a file under `target/`, pass
`--body-file`, then delete the file.

## PR Workflow

### Creating a PR

An agent never pushes (`AGENTS.md`), so a PR is opened only for a branch the
maintainer has already pushed, and only when he asks:

```bash
gh pr create --base main --head <branch> --title "<up to 70 characters>" --body-file target/pr-body.md
```

### PR Template

```markdown
## Summary

[1-2 sentences on what changed and why]

## Changes

- [Specific change 1]
- [Specific change 2]

## Testing

- [ ] `cargo fmt --check` — pass
- [ ] `cargo clippy --all-targets` — 0 warnings
- [ ] `cargo test --workspace` — pass
- [ ] Manual GUI testing (if UI changes)

## Notes

[What was not included, known limitations, blocked features]
```

### Review Checklist (self-review before merge)

1. Are all new user-facing strings wrapped in `i18n()`?
2. Do passwords use `SecretString`?
3. No `unwrap()`/`expect()` in new code?
4. Is CHANGELOG.md updated?
5. Do property tests cover the new logic?

## Issue Workflow

Creating an issue is visible to everyone; do it only when the maintainer asks.

### Creating a bug issue

```bash
gh issue create --title "[Component] Short description" --label bug --body-file target/issue-body.md
```

The body holds steps to reproduce, expected vs actual, and logs.

### Creating a feature issue

```bash
gh issue create --title "[Component] Feature description" --label enhancement --body-file target/issue-body.md
```

The body holds the use case, the proposed solution and the alternatives considered.

## Release Workflow (with GitHub)

1. Ensure all PRs are merged into main
2. Complete the release checklist (see steering `release.md`)
3. Run `./scripts/release.sh --dry-run` and report its gate list. The maintainer runs
   it for real (`merge → tag → push`). An agent never runs it without `--dry-run`,
   never passes `--yes`, and never runs `git tag`/`git push`.
4. GitHub Actions creates the release automatically once the `v*` tag is pushed.

### Checking CI status

```bash
gh pr checks <number>
gh run list --branch <branch> --limit 5
gh run view <run-id> --log-failed
```

## Useful `gh` commands

| Task | Command |
|------|---------|
| List open issues | `gh issue list --state open` |
| Read an issue | `gh issue view <number> --comments` |
| List open PRs | `gh pr list` |
| Check PR status | `gh pr view <number>` / `gh pr checks <number>` |
| Search code in repo | `gh search code "<query>" --repo totoshko88/RustConn` |
| List recent commits | `gh api repos/totoshko88/RustConn/commits --jq '.[].commit.message' \| head` |
| Get file from repo | `gh api repos/totoshko88/RustConn/contents/<path> --jq .content \| base64 -d` |
