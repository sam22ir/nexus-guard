# Experiment 003 — two agents use Nexus at the same time

> History: an experiment on the old project model. v1 has no projects; see ../v1-rust-plan.md.

> Superseded by VALIDATION-HTTP.md; fake multi-provider prototype; stdio-era.

**Date:** 2026-09-24  
**Result:** passed on Linux. This uses fake projects and fake service names only.

## Goal

Prove that Nexus can sit between two agents working on two projects at the same time.

## What we tested

```text
Agent 1 → Project A → Nexus → Project A Supabase
Agent 2 → Project B → Nexus → Project B Supabase
```

The test made two temporary Git folders and two agent sessions:

- `agent-1` worked on Project A.
- `agent-2` worked on Project B.

Each agent asked Nexus for Supabase. Nexus returned the correct fake connection for that agent's project. Both agents also asked at the same time.

## Result

**Passed. Fifteen automated checks passed.**

- Agent 1 received `supabase-project-a-dev`.
- Agent 2 received `supabase-project-b-dev`.
- The two agents did not mix projects during simultaneous requests.
- Agent 1 could not ask for Project B's connection.
- A closed agent could not ask for a service again.
- No secret value was returned to either agent.

A separate run with two temporary folders printed:

```text
agent-1 → Project A → supabase-project-a-dev (secret shown: false)
agent-2 → Project B → supabase-project-b-dev (secret shown: false)
agent-1 asking for Project B's connection: blocked
closed agent-1 asking again: blocked
```

## What this proves

The basic idea works in a small local test: the connection comes from the agent's project, not from one shared “current project.”

## What this does not prove

This is not connected to Codex, MCP, Supabase, Clerk, or real credentials. It does not yet store secrets or provide real service actions. It also has not been tested on Windows or macOS.

## Code

The test is in [`prototype/nexus-check/src/main.rs`](../prototype/nexus-check/src/main.rs).
