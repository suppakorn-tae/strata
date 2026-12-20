# v0.1.0 · Standalone cluster

[Roadmap](../README.md)

Install on a clean host. Initialize, join and restart three voters. Transfer leadership, isolate the former leader and prove only the quorum can commit. Check both locked builds and static shell. Ship Strata only.

Area | Package | Tasks
---|---|---:
Runtime | [S01 · Boot the Strata daemon](S01.md) | 5
Runtime | [S02 · Persist replicated state](S02.md) | 10
Runtime | [S03 · Bootstrap and enroll peers](S03.md) | 6
Runtime | [S04 · Fence leadership and cluster changes](S04.md) | 8
Runtime | [S05 · Ship standalone administration](S05.md) | 7
Runtime | [S06 · Release the first tested descriptor](S06.md) | 4
Docs | [SD01 · Write the standalone cluster quickstart and troubleshooting guide](SD01.md) | 1
QA | [ST01 · Check Raft and snapshot invariants with generated sequences](ST01.md) | 1
