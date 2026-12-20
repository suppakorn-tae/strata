# v0.3.0 · Provisioning prerequisites

[Roadmap](../README.md)

Enroll a worker, configure storage, enable a verified image and select placement. Race allocations. Confirm isolated networks, VIP takeover, nested reservation recovery and device inventory.

Order | Task | Package
---:|---|---
522 | [S09-01 · Read network interfaces](S09.md#s09-01) | Report host inventory
523 | [S09-02 · Discover PCI identities](S09.md#s09-02) | Report host inventory
524 | [S09-03 · Sample storage capacity](S09.md#s09-03) | Report host inventory
525 | [S09-04 · Expire disconnected inventory](S09.md#s09-04) | Report host inventory
553 | [S10-01 · Stream ReadBlob into staging](S10.md#s10-01) | Transfer verified images
554 | [S10-02 · Check digest before promotion](S10.md#s10-02) | Transfer verified images
555 | [S10-03 · Serialize cache fills](S10.md#s10-03) | Transfer verified images
556 | [S10-04 · Recover partial downloads](S10.md#s10-04) | Transfer verified images
584 | [S11-01 · Create VXLAN per VPC](S11.md#s11-01) | Apply network state
585 | [S11-02 · Apply nftables policy](S11.md#s11-02) | Apply network state
586 | [S11-03 · Reconcile public mappings](S11.md#s11-03) | Apply network state
587 | [S11-04 · Validate guest VIP claims](S11.md#s11-04) | Apply network state
588 | [S11-05 · Reconcile DNS records](S11.md#s11-05) | Apply network state
589 | [S11-06 · Remove last local VPC configuration](S11.md#s11-06) | Apply network state
