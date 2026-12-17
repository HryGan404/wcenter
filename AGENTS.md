# wcenter

## Development

- Use the relevant GitHub issue for requirements and acceptance criteria.
  Treat completed issues as history. Flag differences between requested and observed behavior.
- Run `scripts/verify.py` for local checks. See `docs/verification.md` for host setup
  and the relevant workflow in `.github/workflows/` for CI failures.
- For packaging or publication, follow `docs/releasing.md`.

## Documentation

- Use `GLOSSARY.md` for product terminology. Add only lasting domain distinctions.
- For architecture changes, read the relevant decisions in `docs/adr/`.
  Cite conflicting decisions and explain the trade-off. Link replacements in both directions.
- Update affected guidance only. Keep both READMEs aligned when user instructions change.
  Link to scripts for verification steps. Keep feature specs and progress in issues.

## GitHub

- For issue operations and dependencies, follow `docs/agents/issue-tracker.md`.
- For triage, choose labels from `docs/agents/triage-labels.md`.
