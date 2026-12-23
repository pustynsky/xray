# Xray repository rules

## Every fix and feature

Follow these steps in order for every bug fix, performance improvement, refactoring
and new feature, including a single request made in chat:

1. **Decide before editing.** Run
   [technical-decision](.github/skills/technical-decision/SKILL.md) in Adaptive
   mode. Independent actors get the original problem, not your preferred solution.
   Reading code and measuring come first when they help to state the problem.
2. **Implement the agreed decision** with regression tests. If new evidence
   changes the risk or the contract, update the decision before continuing.
3. **Get acceptance from QA and Product** on the working patch and its validation
   evidence when it changes public behavior or departs from the agreed contract.
   Follow [Post-Implementation Acceptance](.github/skills/autonomous-fixes/SKILL.md#post-implementation-acceptance).
   That section also applies outside a queue; the rest of that skill does not.
   Otherwise state why acceptance is not needed.
4. **Get an independent review** of the final diff, following
   [review routing](#review-routing), before publishing or reporting completion.
   Corrections from review or CI stay under the same decision unless they change
   the risk or the contract.

User approval to implement does not replace step 1. Only the mechanical
corrections defined in that skill skip the actors. If you started without them,
say so and stop editing. Keep the draft in a separate worktree and run step 1
against the clean base revision without showing the draft to the actors.
These steps bind the coordinating assistant; actors and reviewers must not start
other agents.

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
