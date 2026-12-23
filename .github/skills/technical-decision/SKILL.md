---
name: technical-decision
description: "Analyze a technical choice or suspected defect before implementation. Use Quick for one assessment, Deep for independent evidence, or Adaptive before implementing any fix or feature."
argument-hint: "[quick|deep] <problem, constraints and decision to make>"
user-invocable: true
---

# Technical decision

Return a recommendation, not a patch. This step does not authorize edits,
publication, or starting a queue. Only the calling workflow can resume execution.

## Choose the assessment

- **Quick** (default for a question without implementation): one model considers
  all three perspectives. Label it a single assessment, not independent agreement.
- **Deep**: three separate agents, one per role below. An explicit request for
  all three independent actors always selects Deep.
- **Adaptive** (before implementing any fix or feature, alone or in a queue): use
  the highest applicable risk for the unit, including grouped issues. Record the
  choice and why. Reviewers are separate.

| Adaptive scope | Independent actors |
| --- | --- |
| Typo, comment or formatting correction; a refactoring is not mechanical | None; coordinator verifies the correction |
| Local fix, refactoring or performance improvement within an existing contract | Architect and QA |
| Public behavior or contract change, MCP schema, persisted index, installer, architecture, uncertain impact or departure from the agreed contract | Deep |

Use Deep for ambiguous boundaries. A local fix restoring documented parser
behavior is not a contract change; changing the documented result is.

## Gather evidence

For independent work, give each selected role a fresh, isolated context with
the same original problem, target revision, constraints and its own deliverable.
Launch in parallel where supported. Even if sequential, collect all first reports
before sharing proposals or peer findings. If the host cannot isolate contexts
or supply a required role, report the gap instead of simulating independence.

Require Xray in every actor prompt and use it in Quick for code discovery.
Load deferred tools via tool search. Each actor inspects relevant sources itself:
`xray_fast` for paths, `xray_grep` for text, `xray_definitions` with `includeBody`
for logic and `xray_callers` for impact. Check revision-sensitive evidence with
`xray_branch_status`. Report `Xray unavailable` with the exact error on failure.
If Xray initialization fails, retry once; if it still fails, report the exact
error and continue with permitted direct reads rather than retrying unchanged.
Launch actors in background mode when same-task follow-up may be needed; a
synchronous actor cannot be resumed with `write_agent`.
Use permitted document reads for unindexed Markdown. Mark missing or mismatched
evidence explicitly; never infer behavior from unavailable code.

| Role | Deliverable |
| --- | --- |
| Architect | Root cause or design constraint, controlling locations, affected contracts, simplest complete solution and viable alternatives with trade-offs. |
| QA | Reproduction input, expected vs observed result, a regression test that would fail before the fix, a neighboring valid control and other affected paths. For performance, specify workload and threshold. |
| Product | User scenario, expected observable behavior, compatibility, errors, migration or recovery, and measurable acceptance criteria. |

Separate proposed checks from executed results. For example, if negative offsets
are invalid, check `-1` for the documented error and `0` for the first result.

## Coordinator decision

For each item, reconcile facts against source locations, tests and the user
contract. For suspected defects distinguish `PROBLEM`, `FALSE POSITIVE` and
`NEED CONTEXT`. Give the counterexample or missing fact for the latter two;
neither justifies a fix. For design choices compare only viable options.

After initial reports, test material objections against evidence. Request one
focused clarification round only if needed. Agreement on the first pass is fine.
Choose on evidence, not votes or unanimous approval. If a material conflict or
required evidence gap remains, report the blocker instead of guessing.

Return the mode, participants, decision, decisive evidence, trade-offs, acceptance
checks and unresolved risks per item. Preserve dissent without a debate transcript.

Examples: `/technical-decision quick Is this warning a false positive?` or
`/technical-decision deep Should incremental updates replace full index rebuilds?`
