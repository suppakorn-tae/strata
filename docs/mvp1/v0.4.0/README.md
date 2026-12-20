# v0.4.0 · First Orb

[Roadmap](../README.md)

Create through the exported dashboard. Boot on KVM, test watcher and writer permissions, attach and grow a disk, cold move, detach hardware and delete. Verify zero leaked allocations.

Order | Task | Package
---:|---|---
872 | [S12-01 · Allocate LVM volume](S12.md#s12-01) | Manage logical volumes
873 | [S12-02 · Attach on the owner node](S12.md#s12-02) | Manage logical volumes
874 | [S12-03 · Detach without deleting](S12.md#s12-03) | Manage logical volumes
875 | [S12-04 · Grow a volume](S12.md#s12-04) | Manage logical volumes
876 | [S12-05 · Delete unattached storage](S12.md#s12-05) | Manage logical volumes
892 | [S13-01 · Validate Cloud Hypervisor launch spec](S13.md#s13-01) | Run Cloud Hypervisor guests
893 | [S13-02 · Start one KVM guest](S13.md#s13-02) | Run Cloud Hypervisor guests
894 | [S13-03 · Report ListWorkloads and GetWorkload](S13.md#s13-03) | Run Cloud Hypervisor guests
895 | [S13-04 · Wire Power and StopAll](S13.md#s13-04) | Run Cloud Hypervisor guests
896 | [S13-05 · Persist PCI reservation](S13.md#s13-05) | Run Cloud Hypervisor guests
897 | [S13-06 · Support stopped resize](S13.md#s13-06) | Run Cloud Hypervisor guests
898 | [S13-07 · Wire local guest commands](S13.md#s13-07) | Run Cloud Hypervisor guests
899 | [S13-08 · Delete guest resources](S13.md#s13-08) | Run Cloud Hypervisor guests
935 | [S14-01 · Attach to guest output](S14.md#s14-01) | Stream the guest console
936 | [S14-02 · Enforce writer lease](S14.md#s14-02) | Stream the guest console
937 | [S14-03 · Bound slow-client buffers](S14.md#s14-03) | Stream the guest console
938 | [S14-04 · Stream Logs](S14.md#s14-04) | Stream the guest console
943 | [S15-01 · Check cold move eligibility](S15.md#s15-01) | Relocate a stopped guest
944 | [S15-02 · Stage destination disks](S15.md#s15-02) | Relocate a stopped guest
945 | [S15-03 · Verify destination before handoff](S15.md#s15-03) | Relocate a stopped guest
946 | [S15-04 · Recover committed handoff](S15.md#s15-04) | Relocate a stopped guest
