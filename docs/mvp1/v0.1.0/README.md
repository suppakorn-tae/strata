# v0.1.0 · Standalone cluster

[Roadmap](../README.md)

Install on a clean host. Initialize, join and restart three voters. Transfer leadership, isolate the former leader and prove only the quorum can commit. Check both locked builds and static shell. Ship Strata only.

Order | Task | Package
---:|---|---
1 | [S01-01 · Create locked Rust daemon entry point](S01.md#s01-01) | Boot the Strata daemon
2 | [S01-02 · Parse node configuration](S01.md#s01-02) | Boot the Strata daemon
3 | [S01-03 · Open node.db from the shipped schema](S01.md#s01-03) | Boot the Strata daemon
4 | [S01-04 · Expose local health over the Unix socket](S01.md#s01-04) | Boot the Strata daemon
5 | [S01-05 · Define provider interfaces and fake clock](S01.md#s01-05) | Boot the Strata daemon
6 | [S02-01 · Persist term and vote](S02.md#s02-01) | Persist replicated state
7 | [S02-02 · Implement Vote eligibility](S02.md#s02-02) | Persist replicated state
8 | [S02-03 · Append durable log entries](S02.md#s02-03) | Persist replicated state
9 | [S02-04 · Implement AppendEntries](S02.md#s02-04) | Persist replicated state
10 | [S02-05 · Advance commit by majority](S02.md#s02-05) | Persist replicated state
11 | [S02-06 · Apply a committed SQLite proposal](S02.md#s02-06) | Persist replicated state
12 | [S02-07 · Recover the apply loop](S02.md#s02-07) | Persist replicated state
13 | [S02-08 · InstallSnapshot into staging](S02.md#s02-08) | Persist replicated state
14 | [S02-09 · Implement StoreService.Propose](S02.md#s02-09) | Persist replicated state
15 | [S02-10 · Serve GetState and WaitApplied](S02.md#s02-10) | Persist replicated state
16 | [S03-01 · Initialize the first voter](S03.md#s03-01) | Bootstrap and enroll peers
17 | [S03-02 · Create expiring join tokens](S03.md#s03-02) | Bootstrap and enroll peers
18 | [S03-03 · Authenticate Join](S03.md#s03-03) | Bootstrap and enroll peers
19 | [S03-04 · Bootstrap peer mTLS](S03.md#s03-04) | Bootstrap and enroll peers
20 | [S03-05 · Renew a peer certificate](S03.md#s03-05) | Bootstrap and enroll peers
21 | [S03-06 · Rejoin from disk](S03.md#s03-06) | Bootstrap and enroll peers
22 | [S04-01 · Validate lease configuration](S04.md#s04-01) | Fence leadership and cluster changes
23 | [S04-02 · Expose GetStatus and WatchLeadership](S04.md#s04-02) | Fence leadership and cluster changes
24 | [S04-03 · Implement GetConfig and UpdateConfig](S04.md#s04-03) | Fence leadership and cluster changes
25 | [S04-04 · Apply UpdateMember](S04.md#s04-04) | Fence leadership and cluster changes
26 | [S04-05 · Guard RemoveMember](S04.md#s04-05) | Fence leadership and cluster changes
27 | [S04-06 · Implement TransferLeadership and TransferLeader](S04.md#s04-06) | Fence leadership and cluster changes
28 | [S04-07 · Fence VIP announcements](S04.md#s04-07) | Fence leadership and cluster changes
29 | [S04-08 · Heal a partition](S04.md#s04-08) | Fence leadership and cluster changes
30 | [S05-01 · Create local socket client](S05.md#s05-01) | Ship standalone administration
31 | [S05-02 · Wire init and join commands](S05.md#s05-02) | Ship standalone administration
32 | [S05-03 · Render GetNodeStatus](S05.md#s05-03) | Ship standalone administration
33 | [S05-04 · Expose cluster inspection commands](S05.md#s05-04) | Ship standalone administration
34 | [S05-05 · Wire cluster mutation commands](S05.md#s05-05) | Ship standalone administration
35 | [S05-06 · Stream Journal](S05.md#s05-06) | Ship standalone administration
36 | [S05-07 · List orders and tasks](S05.md#s05-07) | Ship standalone administration
37 | [S06-01 · Check three-voter recovery](S06.md#s06-01) | Release the first tested descriptor
38 | [S06-02 · Validate release candidate descriptor](S06.md#s06-02) | Release the first tested descriptor
39 | [S06-03 · Run approved stable contract workflow](S06.md#s06-03) | Release the first tested descriptor
40 | [S06-04 · Verify candidate dispatch](S06.md#s06-04) | Release the first tested descriptor
