# Backup destinations and disaster recovery

MVP 1 design and operator rehearsal guide · SD01, SD05, SD08 and D05. Runtime support and live evidence are pending. Do not run a recovery on the only surviving copy.

## Install on one disk

1. Inventory devices with `lsblk -o NAME,SIZE,TYPE,FSTYPE,MOUNTPOINTS,MODEL,SERIAL` and confirm boot, swap, OS and existing data. Back up existing data independently. Stop on an ambiguous device or an existing installation without a verified restore.
2. During a clean install allocate boot, OS, logs, Strata state, image cache and Nephos storage first. Allocate a separate empty partition for guest storage. Select its stable partition ID at join. Never give Strata the parent NVMe, a mounted filesystem or an existing pool. For example, if partitions 1 and 2 contain EFI and root, only the empty partition 3 is eligible. Match serial, size and partition ID before confirming initialization.
3. Strata provisions the VG, metadata, metadata spare and thin data LV. Leave free extents in the VG for growth. Verify actual capacity with `vgs -o vg_name,vg_size,vg_free` and `lvs -a -o vg_name,lv_name,lv_size,data_percent,metadata_percent`. Stop if the reserve is consumed during provisioning. Separate partitions share one hardware failure domain.

Illustrative decimal GB budgets. The guest partition includes both final columns. Subtract metadata, alignment and spare space from the data ceiling before applying the ratio. Adjust OS space for local images, logs and upgrades.

| Disk | OS and host | Guest partition | Data ceiling | VG reserve |
| ---: | ---: | ---: | ---: | ---: |
| 256 | 64 | 192 | 160 | 32 |
| 512 | 64 | 448 | 384 | 64 |
| 1000 | 100 | 900 | 800 | 100 |
| 2000 | 100 | 1900 | 1700 | 200 |

For 384 GB of **measured thin data**, 2× admits up to 768 GB of virtual commitments. At 307.2 GB used the default warning fires. At 345.6 GB Strata blocks new VMs and snapshots. Existing guests can still consume the last 38.4 GB. Writes may queue for 60 seconds by default and then fail. Watch metadata separately. At pressure stop growth, pause write-heavy guests safely, verify backups, extend the affected LV from reserved space or reclaim verified disposable data, then check both percentages before resuming. A snapshot needs free space. Never rely on taking one during exhaustion. Use 1× for conservative admission and continue monitoring snapshots and metadata.

**Before storing real data**, configure an external encrypted system backup, keep its private recovery key separately, enable block backups for each workload you need, and rehearse both restores. Both policies start off. A database copy alone cannot recover a cluster.

## Mix a partition and a whole disk

A dedicated OS disk is optional. These are binary GiB, separate from the decimal examples above.

| Device | Host allocation | Pool input | Example VG free | Upper bound before metadata |
| --- | ---: | ---: | ---: | ---: |
| A, 256 GiB | 64 GiB including boot | 192 GiB empty partition | 20 GiB | 172 GiB |
| B, 256 GiB | 0 GiB | 256 GiB empty disk | 26 GiB | 230 GiB |

At A4 select **Add disk or partition** for B. The planned join command repeats `--disk` for A's partition and B's whole-disk stable ID. Never select A itself. The first selection uses `disk_device`, later entries use `additional_disk_devices`. A single selection retains the original wire format. Require support at both ends for multiple inputs. Never silently drop B.

Resolve all aliases first. Reject duplicates, overlapping ranges, a parent with its child, active holders, existing signatures or mounted devices before any initialization. Recheck identities at execution and record progress per device for safe retries. Create one VG and thin pool per input. Verify two unique pool IDs and two independent data and metadata readings. Apply admission and thresholds to each pool. One volume must fit its selected pool. Space on B cannot rescue a full A. Losing A also loses the host OS. Preserve B and recover its mapping before importing it. Neither pool is an external system backup destination.

## Configure destinations in Nephos

An administrator opens Administration → Backups (A21), chooses Add destination, names it, selects a type, supplies the fields below and runs Test connection. Show executor, observed identity, available space, last test and actionable errors before Save. Editing creates a new revision. Re-test before use. Prevent removal while any policy, retained point or job uses it. Project members see approved workload destination names and IDs only.

| Type | Inputs | Executor and checks |
| --- | --- | --- |
| NFSv4.x | Server, absolute export, optional relative directory | Strata negotiates v4 only and validates export identity on each eligible host |
| SMB 3.x | Server, share, relative directory, username and write-only credential | Strata requires SMB3 and resolves a sealed credential reference at execution |
| External USB | Attached host, filesystem UUID, relative directory | Pin to that host, reject ambiguous UUIDs and system devices, never format or mount a substitute |
| Existing path | Absolute path, expected mount identity, eligible host | Admin supplies the mount. Strata only validates and uses it |

Managed targets need no SSH or fstab edits. Strata owns private mounts, bounded retries and reconnect, rechecks identity after reconnect and releases only its own mounts after the last user. Test with an isolated create, read, verify and delete probe. A test never changes policy. Reject traversal, symlink escape, arbitrary mount options and embedded credentials. Use a verified directory handle throughout I/O. A missing, replaced, read-only or full mount fails the job and raises an alert. Never create the directory on the OS filesystem as a fallback.

The administrator confirms physical independence for system targets. Reject known cluster-backed storage, root filesystems and unverified paths even when marked external. A remote hostname alone cannot prove independence. A USB drive on a failed host must be moved and verified before reuse. Run block jobs on the workload host and system jobs on eligible control nodes. A new leader must acquire the committed job lease and revalidate access. If no eligible executor can reach the destination, fail visibly. No implicit destination change. Native S3 is deferred.

## Choose coverage

- **Block storage** (S8–S10). A project member chooses an approved destination, interval from enablement or cron, retention and optional first run. Include the root disk and attached data volumes. Record each volume ID, size and digest with a full compressed snapshot per disk. Coordinate guest quiescence when application consistency is required. A local snapshot dies with its disk. Another node is eligible for block backups but remains vulnerable to cluster loss.
- **System** (A21). An administrator selects an external destination, provides a public encryption recipient and confirms custody of the matching offline private key. Set a UTC cron schedule and successful-copy count or run manually. Keep the key, destination access instructions and compatible installer outside the cluster and separate from the archive. Record a successful restore before retiring an old key. Database-only copies remain a separate diagnostic operation.

Use separate namespaces by cluster, category and run ID. Record destination and revision on every point. Share the aggregate bandwidth cap (default 1 Gbit/s). Stage privately, authenticate and verify all data, then publish the completion manifest last. Consumers ignore staging files. Retry by run ID without duplicate points. Retention applies per policy only after verification and skips active restores and the last verified point. Report missed schedules, failures, age and last verified success. Never put credentials or private keys in events, logs, job payloads or API responses.

## System archive contract

Capture a consistent committed Raft snapshot with membership and cluster identity, sealed CA and the material needed to recover its sealing secret, plus the matching managed Nephos database and applied marker. Use a snapshot barrier and consistent SQLite backup, never a live file copy. Collect versioned node specifications, inventory and configuration at the recorded generations. Abort on missing nodes, mismatched indexes, changing generations or incomplete trust material. Include encrypted cluster configuration needed for recovery. Supply destination access separately to avoid depending on the lost cluster.

Use an established authenticated encryption format with the external recipient. Bind the manifest, component digests, cluster ID, run ID, creation time, schema and software versions, Raft term/index and per-node generation to the encrypted archive. Never store the recovery private key with it. Verify transfer integrity and validate decryption in an isolated offline rehearsal. Guest bytes require separate block points.

## Recovery decision tree

First isolate failed hardware and fence previous writers. Preserve surviving disks read-only until identified. Record committed membership, reachable voters, last verified points and expected data loss. A missing VM is unknown. Never start a second copy while its original may run.

| Incident | Procedure |
| --- | --- |
| Dead board, healthy media | Inventory and preserve original disks. Boot a compatible replacement in isolation. Verify unique identity, local specs, pool and guest disks before reconnecting. Never initialize the old partition. |
| Lost compute disk | With quorum, retire the lost identity, provision clean storage, enroll with a fresh token, restore verified blocks and reconcile specs. Record unprotected volumes as lost. |
| Lost voter, majority survives | Check committed membership and any automatic promotion first. Replace only the missing member, catch up the learner and verify quorum and replication before another change. |
| No majority | Stop mutations. Recover original voters to a committed majority. Never lower quorum to count only reachable members. If impossible, fence the entire old cluster before offline recovery. |
| All voters lost or single node destroyed | Use the offline procedure below. If the trust archive or key is missing, bootstrap a new identity and re-enroll clean hosts. Import only independently verified, compatible workload data. A database copy cannot reconstruct the CA. |

### Offline rehearsal on clean hardware

1. Disconnect production networks. Obtain the compatible recovery utility and installer, external destination access, archive and offline key. Require no running cluster, dashboard or existing credentials service. Never expose private material on the command line.
2. Inspect and decrypt into isolated staging. Validate authentication, component digests, formats, versions, cluster ID, CA usability, applied indexes and node inventory before changing any target. Reject wrong keys, incomplete points, corrupt data and incompatible versions. Keep originals untouched.
3. After confirming fencing, restore one isolated initial voter from the verified snapshot using the recovery utility. Rebuild membership explicitly, invalidate stale peer access and reconcile desired state with dispatch and guest autostart paused. Never replay an old live Raft directory on multiple machines.
4. Verify CA issuance, administrator access, projects, ownership, quotas, inventory and pending operation IDs. Enroll replacement peers one at a time. Verify replication and quorum. Reconcile pending operations against observed effects before allowing retries.
5. Restore each selected workload to an isolated target. Verify digests and disk mapping before boot. Check a known file, application consistency, network identity and a single active writer. Resume traffic, dispatch and schedules only after operator approval. Create a fresh verified backup.
6. On failure keep the target isolated, discard only disposable staging, preserve evidence and retry from a known-good point. Stop on uncertain ownership, missing keys, integrity errors or possible split brain.

SD08 must record exact builds, media, elapsed recovery time, recovered point age, missing data, redacted evidence and rollback results for every row. Include failed mount, leader transfer, wrong key, corrupt copy and interrupted restore cases. SD05 verifies bytes independently. SD07 continues to cover upgrades.
