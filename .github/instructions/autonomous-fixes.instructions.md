---
applyTo: "**"
description: "Use for an authorized autonomous fix queue with risk-based technical decisions, conditional acceptance, independent SHIP review, CI and merge gates."
---

# Autonomous Fix Workflow

When the user authorizes autonomous implementation of an ordered task queue, load
and follow [autonomous-fixes](../skills/autonomous-fixes/SKILL.md) before starting.
Apply it throughout that queue, including after context compaction or resumption.
It does not authorize starting the queue when the user only asks to discuss,
plan, or configure the workflow. Unrelated tasks do not require its actors.
