# v0.2.0 · First managed cluster

[Roadmap](../README.md)

Activate once on an empty cluster. Sign in locally and via OIDC, switch projects, revoke membership and lose quorum. Keep authorized reads working. Replay events and exercise both cancellation outcomes.

Order | Task | Package
---:|---|---
212 | [S07-01 · CheckActivation against committed state](S07.md#s07-01) | Activate Nephos safely
213 | [S07-02 · Record EnableNephos attempt](S07.md#s07-02) | Activate Nephos safely
214 | [S07-03 · Resume initialization](S07.md#s07-03) | Activate Nephos safely
215 | [S07-04 · Enforce CheckPeerAccess](S07.md#s07-04) | Activate Nephos safely
235 | [S08-01 · Persist Apply before reply](S08.md#s08-01) | Journal node orders and tasks
236 | [S08-02 · Forward orders through leader mTLS](S08.md#s08-02) | Journal node orders and tasks
237 | [S08-03 · Fence stale generations](S08.md#s08-03) | Journal node orders and tasks
238 | [S08-04 · Implement ReplaceNodeSpec](S08.md#s08-04) | Journal node orders and tasks
239 | [S08-05 · Read GetNodeSpec](S08.md#s08-05) | Journal node orders and tasks
240 | [S08-06 · Journal RunTask](S08.md#s08-06) | Journal node orders and tasks
241 | [S08-07 · Implement CancelTask](S08.md#s08-07) | Journal node orders and tasks
242 | [S08-08 · Stream Watch from cursor](S08.md#s08-08) | Journal node orders and tasks
243 | [S08-09 · Report observed state via StatusService and PushStatus](S08.md#s08-09) | Journal node orders and tasks
