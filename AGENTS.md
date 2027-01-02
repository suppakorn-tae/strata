# Working on MVP 1

One agent can work through the plan. Start from this checkout. No sibling checkout, chat history or local status file is needed. Follow explicit user scope first. Do not start implementation for a planning or review request.

## Startup modes

- **“Let's start single agent”** — work solo. Resume a matching assignment or pick one ready task in this checkout. Do not delegate. If blocked, check the queue for another available task.
- **“Let's start an agent team named NUBILLA FORGE”** — act as the orchestrator. Use the user's team name, allowed models and per-model parallel limits. Follow the team protocol below. A team may have just one available worker.
- For a planning, review or status question, answer the question without starting workers. An explicit user task takes precedence over automatic task selection.

### Team protocol

1. Check which requested models the host can actually launch. Treat each limit as a ceiling on concurrent subagents of that model across the team. Count existing workers. The orchestrator uses a host slot and does not count against subagent limits. Respect lower host limits, available memory and build capacity. Never substitute an unlisted model. If delegation is unavailable, report that and offer solo execution.
2. Check existing team claims and PRs first. Keep a short roster with team, worker, model, task ID, branch, owned files and status. On restart, reconcile it with the host and GitHub before dispatching new work. A shared GitHub username alone does not identify a worker.
3. Run `python3 tools/mvp1/next.py --summary --count N` with N equal to free worker slots. Add `--all-repos` only for work spanning both repositories. Use the matching checkout for each task. The picker suggests work and never reserves it. Check for overlapping files, shared registries, lockfiles and lab use before dispatch. Leave spare slots idle if tasks conflict.
4. The orchestrator coordinates claims and shared files. Recheck the issue after claiming. If GitHub writes are unavailable, coordinate locally and disclose that other sessions cannot see reservations. Give each worker one isolated worktree and a brief with its ID, allowed paths, dependency status, pass condition and test command. Workers follow their brief without picking another task, spawning workers or publishing independently.
5. On completion collect the branch, revision, tests, outstanding risks and blockers. Check the integrated diff and rerun affected tests. Release the worker slot, refresh dependencies and dispatch only newly eligible work. A worker finishing does not close the issue. Follow the normal merge and evidence rules.
6. Delegate review. In team mode the implementer does not review its own work and the orchestrator does not review in its place. Before merge, an independent reviewer — a worker or subagent that did not implement the task — checks the integrated diff against the brief, acceptance criteria and relevant tests. Send its findings to the implementing worker for fixes; the reviewer is read-only and does not edit, commit or publish. The orchestrator then confirms the reviewed revision is the one verified and merged.

### Team cycle reports

Post a short report in chat at startup, after each cycle, and when pausing or stopping. Use the machine’s local time in the heading. Include active tasks and tasks that changed this cycle. Skip unchanged polls.

**<team> · Cycle <number> · <HH:MM>**

| Model (effort) | Task | Status |
| --- | --- | --- |
| <model> (<reasoning effort>) | <task ID> · <short title> | <status> |

Use the actual model and effort when known. Keep blocker reasons in the status cell. If no tasks are available, use one row with dashes for model and task and the reason under Status. Keep the detailed roster for coordination. Omit extra summaries and utilization tables.

## Review scope

For review requests, skip task selection and implementation setup. Start with the requested diff, its acceptance criteria and relevant tests. For routine solo development, check your own diff once. In team mode, review is delegated under the team protocol; the orchestrator still checks the integrated diff and verification before merging. Skip a separate hotspot review unless requested or a concrete risk warrants it.

- For copy, styling or mechanical edits, verify the intended change and stop. For generated output, check the source change and regeneration result.
- Expand only to answer a specific question about a plausible regression. Follow the affected caller, contract or state transition until the question is resolved. If order replay changes, check whether a restart can apply the same order twice.
- Report actionable defects with location, trigger and impact. Skip unrelated cleanup, speculative concerns and style checks covered by automation. If clean, say so briefly and identify any material verification gap.
- On follow-up, check the new diff and unresolved findings. Keep required CI and maintainer approvals in place.

## Pick one task

1. Read [the roadmap](docs/mvp1/README.md), [CONTRIBUTING.md](CONTRIBUTING.md), [CODING_STANDARD.md](docs/CODING_STANDARD.md) and [CI.md](docs/CI.md). Check branch and local changes. Preserve unrelated edits.
2. Use the requested task ID if provided. Otherwise check `gh issue list --assignee @me` for an existing assignment and inspect its latest handoff and PR. Resume only work belonging to this agent. When sharing a login, check the claim comment and branch.
3. For fresh work run `python3 tools/mvp1/next.py`. It uses GitHub CLI authentication to read both issue lists and prints one unassigned task in this repository. Check the linked issue again before claiming. When authorized, use the claim command below before starting or dispatching work. For a task already identified, run `python3 tools/mvp1/next.py --show ID` and verify its prerequisites.
4. Without GitHub access, `--offline` only previews the initial plan. Do not infer current availability or claim a task from a preview. If no issues are published, the maintainer can initialize the Project from nephos-platform/tools/mvp1. Publishing issues, pushing branches and releasing require authorization. Follow the merge rule below for open PRs.

If the environment provides GitHub tools instead of gh, read the same issue list through those tools. Match the task ID in brackets. Check open assignments, the blocked label and completed prerequisites across both repositories. Use the local issue brief for context. Do not infer that missing issues are complete.

## Before creating GitHub issues

1. Read the target repository's AGENTS.md, roadmap and relevant task brief. Search open and closed issues for duplicates and inspect a neighboring issue in the same package. Update existing issues in place.
2. For MVP 1 work, follow nephos-platform/tools/mvp1/README.md. Use the canonical plan to determine the task ID, dependencies and milestone. Never guess the next ID. If a task is missing, prepare the plan change first. Verify both repositories' main branches recognize the task in tools/mvp1/index.json before publishing its hidden marker. Unknown or duplicate markers break the shared picker.
3. Preview the complete issue before publishing. Use the generated `[TASK-ID] Title`, exact `<!-- nx-mvp1:TASK-ID -->` marker, brief, prerequisite links, ownership, pass criteria and evidence checklist. Apply the version milestone and appropriate existing area, type and live-evidence labels. Never create a bare placeholder to fill in later.
4. After publication, read back the issue and verify its metadata, membership in Nephos × Strata · MVP 1, status and availability. Follow the Project sync instructions for missing fields. If access or registration blocks a step, report exactly what remains unverified.

## Claim and release

The solo agent or team orchestrator runs these commands from either checkout. Substitute the task ID, worker, actual model, effort and branch. Use `unknown` for unavailable model or effort information. Serialize claims under a shared login. Workers must not claim again.

```sh
python3 tools/mvp1/activity.py claim ID --agent WORKER --model MODEL --effort EFFORT --branch mvp1/ID-topic
python3 tools/mvp1/activity.py release ID --agent WORKER --branch mvp1/ID-topic
```

Claim only a ready issue. Check for the assignment, claim comment and `Claimed In Progress` result before dispatch. If the command fails, inspect the live assignment and comments before retrying. Use `python3 tools/mvp1/activity.py sync` to repair a stale Project. Local-only work cannot reserve the issue or move a card.

Use a same-repository PR to main and link the issue in Development or with `Closes #NUMBER` when merge completes the task. For evidence or approval gates, use a plain issue reference until closure is authorized. Keep the claim while the PR is open. Release only when handing back unfinished work after the PR is closed. A reopened issue needs a fresh claim.

## Merge when ready

Unless the user asks to hold, the solo agent or team orchestrator should merge its assigned PR to main without asking again once the final diff has been reviewed (in team mode, by the delegated independent reviewer), the work is confirmed ready, and CI passed on the latest commit. Respect required reviews, unresolved feedback, branch protections and merge queues. Merge the verified commit only. If the PR changes, review the changes and check CI again. Confirm the merge on GitHub and report the result.

## Work and handoff

Inherit exact Rust pins from the root Cargo.toml with `workspace = true` and commit Cargo.lock changes with the first consuming crate. Use [the pinned Cloud Hypervisor pair](runtime/cloud-hypervisor/README.md) for Linux guest tests. Verify both checksums before installation.

- Use one task per branch, named `mvp1/ID-short-topic`. A package is context. Implement only the selected task and its focused tests. Use the repository contracts as authoritative. Use the [architecture index](docs/design/README.md) to read the relevant lines of `docs/design/architecture.tex`. Open the PDF for diagrams.
- Check required IDs, including the other repository. If a dependency reopens or an input is unavailable, record the reason, required decision and exact unblock test. Use the blocked label when authorized. Avoid speculative implementations. Pick another ready task if the request permits.
- Parallel work is optional. Use separate worktrees and `--count 2` for independent suggestions. Coordinate edits to lockfiles, shared routers, schemas and generated contracts. Serialize live checks when using the same lab. Never use production data.
- Run focused tests and `ci/check --quick` before committing. Use `ci/check` for full verification when needed. Report actual commands, failures and unverified cases. Mocks cannot substitute for live acceptance. Never expose credentials in logs or issue notes.
- Use Conventional Commits for commits and squash titles. Format `type(scope): imperative summary`. Use feat for behavior, fix for corrections, test for coverage, docs for documentation and build or ci for tooling. Use ! and a BREAKING CHANGE footer for incompatible changes. Keep the task ID in the body or PR. Match the actual change if the suggested message differs.
- Leave a resumable handoff with task ID, branch, revision, changed paths, test results, blockers and next action. Link the PR to its GitHub issue. Close only after merge or verified evidence. Release gates require explicit approval and a tested Strata pin for Nephos.

## Strata

Use VM, microVM and container in Strata. Nephos owns product names. For CLI work, follow the [stratactl design](docs/design/stratactl.md). Read the relevant RPC in contracts/strata/v1 and storage constraints in database/strata-node.sql and database/strata-cluster.sql. Keep standalone operation and stratactl in scope. Follow docs/CI.md for descriptor compatibility. Never invent a release tag.

`feat(daemon): validate node configuration before binding`
