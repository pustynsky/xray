# Xray repository rules

## Build and validation

- Build the CLI with `cargo build --bin xray`. For a focused regression run
  `cargo test --bin xray <filter>` and confirm the expected tests ran. A library
  run misses binary tests. Broaden to `cargo test --bin xray` for shared behavior
  and select integration tests separately with `cargo test --test <target>`.
- Use the [validation matrix](.github/skills/xray-review-playbook/validation-matrix.md)
  for required checks by surface. During iteration, run the smallest tests that
  can catch the regression. Run all required checks on the candidate patch before
  review, not after every edit. These examples do not expand agent permissions.
- Keep edits separate from builds and tests. Inspect the completed diff before
  validation; if a tool call is interrupted, check the worktree before retrying.
  Repeat checks after relevant changes or new evidence, or when prior results are
  incomplete or not reusable.
- Reuse a release binary for functional comparisons on the same revision and
  build configuration. Rebuild when either changes or when measuring a new
  release-specific behavior or performance.
- Match local style by hand. Never run or recommend `cargo fmt` or `rustfmt`,
  including check modes: the repository hook rejects them to avoid unrelated churn.
- For user-facing changes, update `CHANGELOG.md` and run
  `scripts/check-product-names.ps1`. Inspect changed paths outside its coverage
  separately, including untracked files and `.github` Markdown.

## Review routing

- `xray-script-reviewer`: installer, setup, Git filters, shell scripts and their
  tests and documentation.
- `xray-code-reviewer`: Rust, Cargo, MCP/CLI, other documentation, configuration
  and CI, including agent and skill definitions.
- Launch reviewers and actors in background mode when follow-up may be needed;
  synchronous agents cannot be resumed with `write_agent`.
- For mixed changes assign disjoint scopes to both. Report each verdict and gaps;
  reuse unchanged coverage. The [review instructions](.github/instructions/review-agent.instructions.md)
  specify when independent review is required.

## Learnings

- **Merging Xray PRs:** For non-draft PRs created or updated as part of an
  implementation task, merge without asking again once all required reviews
  are satisfied and CI passes on the latest head, unless the user asks to hold.
  Merge only that verified commit, respect branch protections, and confirm that
  GitHub reports the PR as merged. Review-only requests do not authorize merging.
