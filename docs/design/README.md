# Architecture guide

[Single and mixed disks, backup destinations and disaster recovery](backup-recovery.md)

[Searchable TeX](architecture.tex) · [Rendered diagrams and document](architecture.pdf) · [Documentation](../README.md)

Strata runs the nodes and owns Raft. Nephos provides the control plane, API and dashboard. The two repositories exchange a versioned gRPC descriptor. MVP 1 includes VMs and stratactl. Check the milestone before using sections on later products.

Search for a decision ID with `rg -n -F "D-116" docs/design/architecture.tex`. Check the decision register for superseded entries. For an implementation task, confirm exact fields and responses against the repository contracts.

[stratactl operator CLI design](stratactl.md) covers commands, RPCs, safety checks, output and exit codes.

[Order and task recovery](order-recovery.md) covers durable replies, leader fencing, executor checkpoints and cancellation reporting.

## Service networks

Strata keeps a management VIP for enrollment and cluster traffic. Nephos shares it by default. At activation, choose a dedicated VIP on another VLAN for dashboard, API and CLI access. Both addresses follow one leader. Only nodes with both paths can stand in under this configuration.

[Activation examples](stratactl.md#choose-the-nephos-address-at-activation)

## Source map

Topic | Lines | Includes
---|---:|---
[Overview](architecture.tex#L184-L211) | 184–211 | See section text
[Comparison with existing platforms](architecture.tex#L212-L292) | 212–292 | Closest projects aimed at a cloud on your own hardware
[Architecture](architecture.tex#L293-L397) | 293–397 | Cluster layout, Who does what, How the components talk
[Resource lifecycles](architecture.tex#L398-L609) | 398–609 | VM, VPC, Node, Disk, Virtual IP, DNS record, API token, Device
[Strata: the node engine](architecture.tex#L610-L713) | 610–713 | What it is, Workload runtimes, Serial console, Standalone Strata and optional Nephos (D-113), stratactl, Upgrades, Cluster: Raft in Strata, Joining and trust, Metrics reporting
[Nephos: the control plane](architecture.tex#L714-L807) | 714–807 | What carries over from today's Nephos, Dashboard, Store, Monitoring, Alerts and notifications, Audit log, API tokens
[Networking](architecture.tex#L808-L974) | 808–974 | Services, VPC model, Data plane, Security groups, DNS inside a VPC, Reaching a workload, Virtual IPs, Tunnels
[Compute and scheduling](architecture.tex#L975-L1096) | 975–1096 | Sizes, Placement, Resizing, Quotas and projects, Device passthrough, CPU model, Memory on a node
[Storage](architecture.tex#L1097-L1164) | 1097–1164 | Local disks, LVM thin, Images and linked clones, Image catalog and delivery (D-114, D-115), Recipes, Snapshots and backups, Volumes
[Access and identity](architecture.tex#L1165-L1234) | 1165–1234 | Signing in, SSH into a VM, What Nephos keeps
[Failure and recovery](architecture.tex#L1235-L1309) | 1235–1309 | Service addresses and leader lease
[Technology choices](architecture.tex#L1310-L1450) | 1310–1450 | Hypervisor: Cloud Hypervisor, Cloud Hypervisor: verified facts, Containers: Podman, Store: SQLite in Nephos, Raft in Strata, Metrics: built into Nephos, Storage: LVM thin, no Ceph, Networking, protocols and language
[Decision register](architecture.tex#L1451-L1667) | 1451–1667 | Replaced earlier decisions
[Release acceptance](architecture.tex#L1668-L1690) | 1668–1690 | See section text
[Not decided](architecture.tex#L1691-L1786) | 1691–1786 | Proposed, not confirmed, Parked, Closed since the last version

The TeX and PDF are snapshots of the shared design. To rebuild locally, run `latexmk -pdf architecture.tex` from this directory with the bundled logo files.
