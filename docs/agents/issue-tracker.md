# GitHub Issues

Use `gh` for issue operations. Include comments when reading a ticket.
Before creating the first issue in a session, check `gh repo view --json nameWithOwner`
against the user's repository. In a fork, `gh` may default to the upstream project.
Resolve any mismatch before publishing.

- **PRs as a request surface: no.** Triage issues. A bare number can also identify a PR.
- **Subtasks** — Use GitHub sub-issues. If unavailable, add `Part of #<parent>`
  to the child and link it from the parent's task list.
- **Blockers** — Use native issue dependencies. If unavailable, list blockers
  under `Blocked by: #<number>` in the issue body. Work is unblocked when all
  blockers are closed.
- **Closing** — Post the resolution as a comment before closing. For an already
  closed issue, use `gh issue comment` so the explanation is recorded.
