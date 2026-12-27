<!-- Defines the MVP 1 command-line interface between local operators and Strata. -->
# stratactl · Operator CLI design

[Mixed disks, backup destinations and offline recovery](backup-recovery.md) · A4, A21, S9, SD01, SD05 and SD08.

**Target: MVP 1.** This is an implementation specification. The CLI binary has yet to ship. [S05](../mvp1/v0.1.0/S05.md) delivers the first subset. The rest follows the owning runtime features. The [architecture](architecture.tex#L638-L657) governs behavior and the [v1 contracts](../../contracts/strata/v1/) govern the wire format.

Run `stratactl` on the node you intend to administer. Start with these questions.

| Question | Command |
| --- | --- |
| Which node am I on? Is Nephos managing it? | `stratactl status` |
| Who leads the cluster? Is there quorum? | `stratactl cluster status` |
| What runs here? | `stratactl list` |
| Why is a VM down? | `stratactl show web-01`, then `stratactl logs web-01 --tail 50` |
| Did a local change get overwritten? | `stratactl orders --resource ID` |
| Is a restore still running? | `stratactl tasks --running` |

The interface takes resource files and output selection from [kubectl](https://kubernetes.io/docs/reference/kubectl/quick-reference/), direct VM verbs and console detach from [virsh](https://www.libvirt.org/manpages/virsh.html), and local status and service operations from [systemctl](https://man7.org/linux/man-pages/man1/systemctl.1.html). It does not depend on those binaries.

## Workload terminology

Strata calls a runnable unit a **workload**. Nephos owns the product names. Use only the following infrastructure terms for Strata commands, help, completion, diagnostics, manifests, tables and structured results.

| Workload | CLI kind and runtime key | v1 kind number | WorkloadSpec runtime field | Availability |
| --- | --- | ---: | ---: | --- |
| Virtual machine | `vm` | 1 | 20 | MVP 1 |
| MicroVM | `microvm` | 2 | 21 | MVP 2 |
| Container | `container` | 3 | 22 | MVP 2 |

Use shared verbs such as `stratactl list --kind vm` and `stratactl start web-01`. No product-name aliases. In MVP 1 complete only `vm` and report exit 9 for the two reserved kinds.

The [v1 runtime fields](../../contracts/strata/v1/common.proto) use the same names. Map the lowercase kind to WORKLOAD_KIND_VM, WORKLOAD_KIND_MICROVM or WORKLOAD_KIND_CONTAINER. For example, a workload spec uses `kind: vm` and a sibling `vm` object for runtime settings. Require exactly one matching runtime. Apply the same mapping to nested specs, including restore and move requests, and reverse it for output. Preserve opaque IDs, user-assigned names and guest content verbatim subject to escaping and redaction. Never rewrite arbitrary strings. Unknown kind numbers remain numeric in structured output and display as `unknown` in tables. Reject them on writes.

## Operating model

- A short-lived Rust client talks gRPC to `/run/strata/strata.sock`. Require effective UID 0. Check that the endpoint is a root-owned socket with mode 0600 and verify root peer credentials. The daemon independently checks `SO_PEERCRED`. Never start a daemon, elevate privileges, edit databases or contact Nephos as a fallback.
- Local means this node, including workload, storage, network, task and upgrade operations. To work elsewhere, sign in to that host. Cluster reads show the local view with its observation time. Leader writes on a follower fail with the current leader ID when known. Never redirect writes silently.
- Resolve a workload by exact ID first, then unique case-sensitive name. Reject ambiguous names and list matching IDs. Resolve to the ID before confirmation and dispatch. Other identifiers are full IDs. No prefix matching, glob expansion or implicit selection of the first result.
- **Standalone** permits local administration without projects, accounts or a scheduler. **Preparing** keeps diagnostics available, allows the active activation request to resume and rejects new mutations. Allow read-only console access. **Nephos** retains root access even during an outage. The newest order wins. Nephos may reapply its own state, including deleting an unlisted workload and its disks. Warn before local spec, power and task changes. Require confirmation for managed creates. Reachability never determines mode.
- Read mode from cluster status before mutations on an enrolled node. Show the node, mode and affected IDs in prompts. Refuse unsafe writes if mode is unknown. Daemon checks of authorization, mode, fencing, capacity, generation and quorum remain authoritative even after a successful preflight.

## Grammar and defaults

```text
stratactl [GLOBAL...] COMMAND [SUBCOMMAND...] [ARG...] [OPTIONS...]
stratactl help [COMMAND [SUBCOMMAND...]]
stratactl completion bash|zsh|fish
stratactl version [--client]
```

Lowercase kebab-case. Global flags work before or after the command. Support `--flag value`, `--flag=value` and `--` before positional values. Reject unknown, duplicate scalar, conflicting and irrelevant options before connecting. No interactive shell, implicit aliases or abbreviated flags. A bare invocation prints top-level help and exits 0. An incomplete command group prints usage on stderr and exits 2.

| Option | Contract |
| --- | --- |
| `-h, --help` | Offline help for the selected path. Show purpose, scope, syntax, defaults, risks, examples and related commands. |
| `--version` | Alias for `version --client`. Plain client version and supported API version. `version` also queries the daemon version and cluster minimum API minor. |
| `-o, --output human\|wide\|json\|yaml` | Default human even when piped. Wide adds list columns. Structured modes use the schema below. |
| `--no-headers` | Omit table headings for human or wide lists only. |
| `--color auto\|always\|never` | Auto colors each terminal independently unless `NO_COLOR` is nonempty or `TERM=dumb`. Structured output never has color. |
| `--timeout DURATION` | RPC deadline. Default 10s, 60s for init and activation, 15m for upgrades and rollback. For stop, restart and stop-all default to grace plus 10s. Streams use the deadline to establish the stream only. |
| `--no-input` | Never prompt. Refuse an unconfirmed action. Incompatible with an interactive console. |
| `-y, --yes` | Explicit approval for a command requiring confirmation. Never grants force, ignores a fence or accepts a different target. |
| `--request-id UUID` | Only for writes carrying OrderMeta and real activation. UUIDv7, generated if omitted. See retry rules below. |

Durations are positive integers with `ms`, `s`, `m` or `h`. Require exact conversion to wire units and reject overflow. Counts are base ten. Timestamps use RFC 3339 with an offset. No implicit config file, remote contexts, endpoint overrides, saved credentials or environment-supplied write flags. Explicit flags override display environment and built-in defaults. Cluster settings are daemon data, independent of client preferences.

Help, client version and completion work without root or a running daemon. Completion writes a static script to stdout for the requested shell. Complete subcommands, flags, enums and file arguments. Never query inventory, inspect secrets or run a mutation. For example, in Bash use `source <(stratactl completion bash)`. Help and completion must derive from the same command definitions as parsing.

### Example help screen

```text
$ stratactl stop --help
Stop a workload on this node.

Usage
  stratactl stop WORKLOAD [--grace DURATION | --force] [GLOBAL OPTIONS]

Options
  --grace DURATION  Wait for guest shutdown before power-off (default 120s)
  --force           Cut power immediately. Unsaved data can be lost.
  -y, --yes         Approve forced power-off without prompting

Examples
  stratactl stop web-01 --grace 3m
  stratactl show web-01

See also
  start, restart, stop-all, orders
```

## Command reference and RPC mapping

Each row gives the syntax after `stratactl`. Brackets are optional, alternatives use a vertical bar, and uppercase values are operands. Commands accept only their listed options and applicable globals. The first release covers offline commands, setup, cluster administration, status, journal, orders and tasks. Activation follows with the first managed cluster. Gate later commands on their implementing service. An unavailable RPC returns exit 9 with the required feature name.

### Bootstrap and cluster

[BootstrapService](../../contracts/strata/v1/bootstrap.proto) and [ClusterService](../../contracts/strata/v1/cluster.proto) operate through the local socket.

| Syntax | RPC and behavior |
| --- | --- |
| `init --name NAME --vip CIDR --interface IFACE --disk DEVICE [--node-name NAME] [--address IP]` | BootstrapService.Init on a fresh node. Split the VIP and prefix. Default node name to hostname and address to the unique matching management address on IFACE. Require an explicit address if ambiguous. Populate NodeFacts from host inventory and installed daemon settings. Confirm the persistent disk identity and capacity. Reject a mounted, in-use or system disk. |
| `join-token --node NAME [--disk DEVICE ...] [--ttl DURATION] [--token-file PATH]` | ClusterService.CreateJoinToken on the leader. Omit devices for discovery and confirmation on the new host. For automation bind each distinct disk or partition in order. Reject overlapping devices and unsupported multi-device joins before initialization. Default 10m in seconds, subject to server policy. Return ID, expiry, CA fingerprint and one-time token as described below. |
| `enable-nephos [--check] [--nephos-vip CIDR --nephos-vlan ID]` | BootstrapService.EnableNephos on the leader. Check is advisory and uses a separate new request ID. Real activation requires confirmation. |
| `cluster status [--quorum]` | ClusterService.GetStatus. Set require_quorum only with the flag. Print mode, Strata VIP, Nephos endpoint and VLAN when dedicated, leader, term, reachable voters, majority, quorum, commit index and as-of time. |
| `cluster watch` | ClusterService.WatchLeadership with this node ID. Stream leadership events until interrupted. |
| `cluster members` | ClusterService.GetStatus, one row per member. |
| `cluster member show NODE_ID [--refresh-interfaces]` | ClusterService.GetStatus, select exact member. Set refresh_interfaces_node_id only on request, run that read on the leader. |
| `cluster member set NODE_ID [--preferred true\|false] [--leader-rank N]` | ClusterService.UpdateMember. Require at least one change. Preserve explicit false and zero. Lower rank has higher priority. |
| `cluster member remove NODE_ID` | ClusterService.RemoveMember. Fetch quorum-confirmed status, match certificate serial, confirm removal and revocation. Abort if the member or serial changes. No implicit workload migration. |
| `cluster transfer NODE_ID` | ClusterService.TransferLeadership. Verify a reachable voter and quorum. Confirm and report returned leader and term. |
| `cluster config show` | ClusterService.GetConfig. Show all configuration fields with units. |
| `cluster config set OPTION...` | ClusterService.UpdateConfig. Read current config, overlay specified fields, validate the result and confirm. Send exactly the supplied field names in update_fields. |

### Choose the Nephos address at activation

Omit both flags to share the Strata management VIP. To use a separate tagged network, configure VLAN 20 on each potential leader and leave the service IP unassigned. For example, nodes use 192.168.10.11–13 on VLAN 10 and the Strata VIP is 192.168.10.100. On the leader run the check first, then confirm the same settings.

```sh
stratactl enable-nephos --check --nephos-vip 192.168.20.100/24 --nephos-vlan 20
stratactl enable-nephos --nephos-vip 192.168.20.100/24 --nephos-vlan 20
```

The CLI must first read `supports_nephos_vip` from the leader. Refuse the dedicated mode on unsupported or mixed versions before sending either request. Require a pair, a distinct network and a usable unicast address. Reject overlapping subnets, duplicate addresses, invalid tags, ambiguous interfaces, missing routes and unqualified guards. Report blockers per voter. Resolve interfaces by tag on each node. Compute-only nodes lacking the second path stay out of promotion and leadership transfer.

Recheck under the activation barrier. Commit the address, prefix and tag with the attempt. Reuse an ID only with identical inputs. Existing activations stay shared after migration. The endpoint is read-only after activation. A Nephos network failure leaves control traffic on the Strata VIP and never exposes the dashboard there in dedicated mode.


Config options map to snake_case wire fields. Support `--name`, `--vip CIDR` (both vip_address and vip_prefix_len), `--voter-target N`, `--promotion-wait DURATION`, `--lease DURATION`, `--election-timeout DURATION`, `--drift-margin DURATION` (durations become *_ms fields) and `--underlay-mtu 1500|9000`. Reject an empty update and require lease plus drift margin strictly below election timeout. Cluster ID and update timestamp are read-only.

**Enrollment.** On the existing leader, issue a token. On the new host, [stratad join](../../contracts/strata/v1/join.proto) owns key creation, CA pinning and JoinService.Join. There is no second `stratactl join` RPC. S05's “join” work covers token issuance and handoff to the daemon. Treat tokens as credentials. Default human output reveals the token once when stdout is a terminal and no file is selected. For automation require `--token-file PATH` on join-token, create exclusively with mode 0600 without following symlinks, and omit the token from all summaries. Require this option when stdout is redirected or structured. Reserve the output file before issuance. Never print secrets on failure or in examples. A protected file input for `stratad join` needs daemon CLI support before documenting an automated handoff.

**Activation.** Report each blocker as node ID, kind and resource ID. A check with blockers or a committed abort exits 5. Never clear resources automatically. Preparation freezes writes across members. Show the active request ID and mode index. If still preparing, exit 5 and instruct the operator to resume with the same ID. A timeout exits 7 and does not release the fence. A new leader resumes committed work. Only a confirmed enabled outcome is success for a real request.

```console
$ stratactl cluster status
Mode         standalone
Leader       node-a
VIP          192.0.2.10
Quorum       yes (3/3 voters up, 2 required)
Term         12
Commit       948
As of        2026-12-20T09:15:00Z

$ stratactl enable-nephos --check
NODE     KIND      RESOURCE
node-b   volume    vol-7
error[ACTIVATION_BLOCKED] 1 resource prevents activation. No resources changed.
```

### Node and workload operations

[NodeAdminService](../../contracts/strata/v1/stratactl.proto) serves local administration. W denotes one exact workload name or ID. In MVP 1, only VMs are creatable.

| Syntax | RPC and behavior |
| --- | --- |
| `status` or `version` | NodeAdminService.GetNodeStatus. Status includes node identity, role, version, certificate expiry, cluster mode, quorum, leader, Nephos reachability, workloads, tasks, pool usage and buffered metrics. Version selects only version fields. |
| `list [--kind vm] [--state STATE]` | NodeAdminService.ListWorkloads. Include stopped VMs. Filter observed state locally using creating, running, stopped, failed, deleting, gone or unknown. |
| `show W` | NodeAdminService.GetWorkload. Include desired and observed generation and power/state, last issuer and sequence, resources, volumes, vNIC, unit, PID, start time and latest message. |
| `start W`, `stop W [--grace DURATION] [--force]`, `restart W [--grace DURATION] [--force]` | NodeAdminService.Power with ACTION_START, ACTION_STOP or ACTION_RESTART. Return the accepted order sequence. Inspect `show` for convergence. |
| `stop-all [--grace DURATION] [--force]` | NodeAdminService.StopAll. Always send stop_strata=true explicitly. Confirm the node-wide outage. Report stopped count and each failed ID. A lost response leaves outcome unknown. |
| `orders [--limit N] [--resource ID]` | NodeAdminService.ListOrders. Default 50, positive limit, newest sequence first. Filter by resource_id. |
| `tasks [--running] [--id TASK_ID]` | NodeAdminService.ListTasks. Set running_only when requested. Select a single exact ID locally, returning a single TaskProgress or exit 4. |
| `logs [W] [-n, --tail N] [--since TIMESTAMP] [-f, --follow]` | NodeAdminService.Journal. Omit W for the daemon journal. Default last 100 lines. Apply since before positive tail. Follow continues with new lines. |
| `console W [--read-only] [--replay BYTES]` | ConsoleService.Attach via the [serial console contract](../../contracts/strata/v1/console.proto). Use GetWorkload and GetNodeStatus to resolve workload and node IDs. |
| `upgrade FILE.deb [--sha256 HEX]` | NodeAdminService.Upgrade. Confirm current version and file digest. Stream bytes in 256 KiB chunks. Set last and SHA-256 on the final chunk only. |
| `rollback` | NodeAdminService.Rollback. Confirm current and previous versions. Refuse if no previous version exists. |

Grace defaults to 120s before forced shutdown. `--force` requests immediate power loss, conflicts with explicit grace and always requires confirmation. Describe the risk to guest writes. Stopping a workload does not delete its disks. Stopping all workloads also stops Strata and can take down a voter. Show quorum impact before approval.

Upgrade a single node per invocation, compute nodes first and control nodes last. Check quorum impact, transfer leadership where required, and verify membership and version after each restart. Read a nonempty regular file from a stable open handle. If provided, validate the expected 64-digit hex digest before transmission. The daemon validates the package before installation. Show from_version, to_version and workloads_untouched. A false workloads_untouched is an operational failure. After a disconnect inspect `version` and `status` before retrying.

**Serial sessions.** Require a terminal for stdin and stdout and human output. Save terminal settings, send open first with read_only, replay_bytes (default 0) and session_label=stratactl, then the current size. Forward subsequent resizes. Wait for status before forwarding raw input. Honor a second writer's read-only downgrade immediately and show it on stderr. Ctrl+] detaches locally without stopping the VM. Ctrl+C goes to the guest in writable mode. Never send input in read-only mode. Restore terminal settings on detach, errors, suspension and catchable termination signals. Resume only after restoring raw mode and size. Exit 0 on normal detach or a clean guest stop, 6 on loss of connection. Never log or record serial bytes. ConsoleService.Logs belongs to later runtimes.

```console
$ stratactl list
ID                                    NAME    KIND  STATE    VCPU  RAM
01960c77-e60b-7000-8000-000000000017  web-01  vm    running     2  4 GiB
01960c77-e60b-7000-8000-000000000023  db-01   vm    stopped     4  8 GiB

$ stratactl start db-01
Accepted order 952 for db-01 on node-a. Check 'stratactl show db-01'.

$ stratactl stop-all
Stop all 2 workloads and Strata on node-a? [y/N] n
Cancelled. No request sent.
```

### Local specifications and long-running work

[OrderService](../../contracts/strata/v1/orders.proto) accepts changes for the local node only. Fill node_id from local status. Never expose OrderService.ReplaceNodeSpec, Raft peer calls, controller database copies, store writes or arbitrary RPC invocation. Root can manage workloads, networks and disks without assuming controller ownership.

| Syntax | RPC and behavior |
| --- | --- |
| `spec [--section workloads\|vpcs\|volumes\|node]` | OrderService.GetNodeSpec. Select workloads, vpcs, detached_volumes or node_config locally. Attached disks belong to workloads. Redact secrets. |
| `apply -f FILE [--validate-only]` | OrderService.Apply. Turn one ChangeSet into ordered SpecChange entries. Print one result per input in original order. Confirm destructive entries together. |
| `delete W [--keep-volume ID]...` | OrderService.Apply with delete_workload. Show all affected disks and which will survive detached. Reject unknown or duplicate keep IDs. Confirm deletion. |
| `task run -f FILE [--task-id UUID] [--validate-only]` | OrderService.RunTask. Submit one Task and print task ID, state and order sequence. Generate UUIDv7 if absent. Track via `tasks --id`. |
| `task cancel TASK_ID` | OrderService.CancelTask. Confirm and send a fresh cancellation request ID. Print the returned state, including an existing terminal outcome. Running tasks may refuse cancellation. |

**File grammar.** `-f` is short for `--file`. Read one UTF-8 JSON or YAML 1.2 document from a regular file or `-` for stdin. Reject duplicate and unknown keys, custom tags, aliases, multiple documents, nulls and conflicting oneof members. Never interpolate environment variables. A file contains exactly `apiVersion: strata.local/v1`, `kind` and `spec`. Inside spec use the [common types](../../contracts/strata/v1/common.proto) and orders contract with original snake_case names, symbolic enums (except [workload kinds and runtime keys](#workload-terminology)) and quoted decimal 64-bit integers. Exclude meta, node_id and task_id at the envelope level. Require exactly one operation per entry. Validate types and ranges before calling the daemon. Validation alone works offline, prints kind and operation count and never promises capacity, quorum or admission.

| Kind | Allowed spec |
| --- | --- |
| ChangeSet | Nonempty `changes` array. Each item is one of put_workload, delete_workload, power, put_vpc, remove_vpc, put_node_config or volume. Use the complete corresponding message as its value. |
| Task | One of snapshot_create, snapshot_delete, snapshot_rollback, backup_run, backup_restore, backup_delete, image_import, image_pull, move_out or move_in with its matching request payload. |

Use integer `resources.millivcpu` and `resources.max_millivcpu` for every kind. Require a positive allocation at or below the maximum. For example, 250 millicores appear as 0.25 in the VCPU column. Preserve the integers in JSON and YAML.

For workloads require a stable workload_id, name, kind, matching runtime, resources, disks, vNIC, desired power and generation. Omit project_id in standalone. Use a strictly newer generation for changed specs. Respect node configuration replay rules. Volume operations use OP_CREATE, OP_GROW, OP_ATTACH, OP_DETACH or OP_DELETE. Validate the target ID, reject shrinking, and require workload_id for attach. Disallow later-runtime fields including tunnels and peering. Require confirmation for deletions, detach, forced power, VPC removal, configuration replacement, snapshot rollback, restore over existing disks, moves and cancellation. Show full target IDs and changed fields without secret values. A file must never bypass the same safeguards as a direct verb.

```yaml
apiVersion: strata.local/v1
kind: ChangeSet
spec:
  changes:
    - volume:
        op: OP_CREATE
        disk:
          volume_id: vol-data-01
          pool_id: pool-main
          size_bytes: "10737418240"
```

```yaml
apiVersion: strata.local/v1
kind: Task
spec:
  snapshot_create:
    targets:
      - snapshot_id: snap-data-01
        volume_id: vol-data-01
```

```sh
stratactl apply -f volume.yaml --validate-only
stratactl apply -f volume.yaml
# After the volume is ready
stratactl task run -f snapshot.yaml --output json
```

For image_import require a verified URL, destination, expected size and digest. For image_pull select exactly one NAS path or peer node. Local file ingestion needs a defined staging mechanism. Do not assume the daemon accepts file URLs. For cold moves keep the source stopped, verify the destination and retain recoverable source data until completion. The two node-local operations are separate tasks. Do not promise an atomic cross-node move.

**Order identity.** For every request carrying OrderMeta, set issuer=ISSUER_STRATACTL, actor=root, issued_at to current UTC, leader_term from current local cluster status and order_id to the request UUID. Emit generated IDs before dispatch on stderr, including task IDs. A transport retry of the same order must preserve the entire payload and IDs. Never silently retry a mutation after an ambiguous failure, generate a replacement ID or invent a higher term. Inspect orders, task status and current spec first. Reusing an ID for changed work is invalid. Power, stop-all, upgrades and token issuance have no client order ID field. Do not advertise deduplication for them.

An admitted OrderService request returns the original reply on replay while the reply is retained. If it has expired, reconcile orders, task status and current spec before starting another operation. [Order and task recovery](order-recovery.md)

## Output contract

Stdout carries results only. Stderr carries prompts, warnings, progress, request IDs and diagnostics. No automatic pager, animation, progress bars or carriage-return updates in pipes. End text records with LF. Human timestamps use local time with numeric UTC offset, including Z at UTC. Machine timestamps are UTC RFC 3339. Use IEC sizes in human output, preserving exact bytes in machine output. Escape terminal control characters in names, messages and journal text. A live serial console is the only raw terminal stream.

Use left-aligned text, right-aligned numbers, two spaces between columns, no borders. Sort names by UTF-8 byte order then ID unless stated. Never truncate IDs or mask state. Wrap details or fall back to labeled blocks on narrow terminals. Use a dash for absent values and explicit `unknown` for unrecognized state. Empty human lists print “No workloads found.” or the equivalent for that resource. Never rely on color alone. Use green for healthy, amber for pending or degraded, red for failed and plain text for other states.

| List | Default columns | Extra wide columns |
| --- | --- | --- |
| list | ID NAME KIND STATE VCPU RAM | IPV4 PID STARTED GENERATION SOURCE |
| cluster members | ID NAME ROLE UP LEADER VERSION | ADDRESS PREFERRED RANK MATCHED_INDEX LAST_SEEN |
| orders | SEQ RECEIVED SOURCE RESOURCE ACTION | TYPE GENERATION PAYLOAD_SHA256 |
| tasks | ID KIND STATE PERCENT STEP | ERROR |
| activation blockers | NODE KIND RESOURCE | No wide mode |

For tasks sort by ID. On `spec` group labeled sections in workloads, VPCs, detached volumes and node settings order. Use IDs as headings within each section. For log streams print timestamp, stream and text. For leadership events print term, leader ID and local leadership flag. Preserve server event order. Show every Apply result with its 1-based input position, outcome and rejection reason. An accepted order is durable intent. Only an observed state confirms reconciliation.

### JSON and YAML

Use a stable envelope with exactly `apiVersion`, `kind` and `data`. The output version is `strata.local/v1`. Use the RPC response type name as kind and its full sanitized message as data. Lists preserve the response wrapper, including empty arrays. Global display flags never change structured values. Emit one JSON object plus LF or one YAML document per finite operation. For journal and leadership streams emit one compact JSON object per line or one YAML document starting with `---` per event. Flush each event. An empty stream emits no records.

Use original snake_case names, full enum names except for the [workload mapping](#workload-terminology), ordinary booleans, numeric 32-bit integers, quoted decimal 64-bit integers, UTC timestamps and base64 for allowed bytes. Include default scalars and empty collections. Omit absent presence-aware fields and inactive oneof alternatives. Preserve unknown enum numbers. Readers must tolerate additive fields. Breaking changes require a new output version. JSON and YAML must decode to the same value.

| Special projection | Kind and data |
| --- | --- |
| version | Version with client_version and api_major, plus strata_version and api_minor_min when connected |
| cluster members | MemberList with members array of MemberStatus |
| cluster member show | MemberStatus |
| tasks --id | TaskProgress |
| spec --section | NodeSpec with node_id and only the selected field |
| --validate-only | Validation with kind and numeric operation_count |
| console, completion, help | Text or terminal only. Reject structured flags. |

```json
{"apiVersion":"strata.local/v1","kind":"ListWorkloadsResponse","data":{"workloads":[]}}
```

```yaml
apiVersion: strata.local/v1
kind: RunTaskResponse
data:
  task_id: 01960c77-e60b-7000-8000-000000000005
  state: TASK_STATE_QUEUED
  order_seq: "953"
```

Omit tokens, private keys, password hashes, SSH authorized keys, cloud-init user_data, sealed secrets and credential-bearing URLs from output and diagnostics. The explicit token handoff is the sole token exception. Allowlist safe task result fields per task kind and suppress unknown entries. Do not echo input files, raw server traces or environment variables. Journal and console content originates outside the CLI and may itself be sensitive. Never copy that stream into diagnostics.

## Confirmation and failure contract

Validate input and perform read-only preflight before approval. Show operation, scope, specific targets and irreversible effects. Default to **no**. Accept only y or yes, ignoring case and surrounding whitespace. Decline or EOF exits 10 without sending the mutation. Prompt on stderr only when stdin and stderr are terminals, output is human, input is available and `--no-input` is absent. Otherwise require `--yes` for actions needing approval. Stdin manifests cannot also provide approval. Recheck target identity and mode before sending. Changed targets require a fresh decision, even with `--yes`.

Human error format is `error[REASON] message` followed by one actionable hint when available. Preserve safe ErrorInfo reasons such as UNSAFE_LEASE_TIMING. Do not report success on a lost connection. In structured mode errors use the selected serialization on stderr with kind Error and fields code, reason, message and optional hint, request_id, task_id and leader_node_id. Emit warnings and request notices as separate records with kind Warning or Notice and the same message and identifier conventions. Frame stderr records like streams. No stdout for failed operations without a response. Keep valid partial responses on stdout, even on failure.

```json
{"apiVersion":"strata.local/v1","kind":"Error","data":{"code":5,"reason":"NOT_LEADER","message":"This node is a follower.","leader_node_id":"node-a","hint":"Run the command on node-a."}}
```

| Exit | Meaning and examples |
| ---: | --- |
| 0 | Completed read, accepted or already applied request, queued task, clean stream end or console detach. Status reads succeed even if the node reports degraded health. |
| 1 | Unexpected internal error, invalid response, data loss or package integrity failure. |
| 2 | Usage, input, range or validation failure, INVALID_ARGUMENT or OUT_OF_RANGE. |
| 3 | Local access denied, wrong peer, UNAUTHENTICATED or PERMISSION_DENIED. |
| 4 | NOT_FOUND, missing local input file or explicit target absent. Empty list filters still succeed. |
| 5 | FAILED_PRECONDITION, ABORTED, ALREADY_EXISTS conflict, RESOURCE_EXHAUSTED, activation blocked or pending, or all changes rejected. |
| 6 | Socket missing, connection refused, UNAVAILABLE or response lost. Write outcome may be unknown. |
| 7 | DEADLINE_EXCEEDED. Report possible continued execution. |
| 8 | Partial Apply success or any failed_workload_ids in StopAllResponse. Inspect each result before retry. |
| 9 | UNIMPLEMENTED or unsupported feature or API version. |
| 10 | User declined, confirmation required or RPC cancelled without a local signal. |
| 130 / 143 | Operator interrupt or termination. Cancel the local stream and restore terminal settings. Submitted tasks continue unless explicitly cancelled. |

Classify transport failures first. For a received ApplyResponse require exactly one recognized result per submitted change. Treat OUTCOME_ALREADY_APPLIED as success. Include rejected indices and reason codes. A successful query reporting a failed task exits 0. Scripts must inspect the returned task state. Do not map unknown outcomes to success.

## Implementation and acceptance

Keep parsing, typed command validation, RPC dispatch and rendering separate. Command definitions own help and completion. The daemon owns durable state, policy and execution. Tests should inject the clock, identity, terminal, UUID generator and transport. Use a private test socket through dependency injection. Production command lines cannot redirect privileged traffic.

| Test | Required evidence |
| --- | --- |
| S05 socket and setup | Offline help and completion without root. Non-root and wrong peer fail 3. Missing daemon fails 6. Fresh init preserves identity across reboot. Enroll a second node with a one-use token and reject replay. |
| S05 cluster | Show local status without quorum. Refuse unsafe writes. Verify exact field masks, false and zero updates, leader hints, serial recheck on removal and leadership stream cancellation. |
| S05 journal and history | Exercise tail, since, follow, disconnect, empty lists, resource filtering, order sequence sorting and single-task lookup. |
| Activation | Check empty, blocked, unreachable and preparing states. Repeat the same ID after leadership change. Prove diagnostics continue, writes remain fenced and no user data is deleted. |
| Workload vocabulary | Round-trip each supported kind and runtime through nested JSON and YAML. Reject mismatched keys and product aliases. Check help, completion and tabular output. Preserve user-provided names. |
| VM lifecycle | Exercise name collision, each power verb, grace, force, managed warnings, terminal detach, a second reader, read-only downgrade and failed stop-all IDs. Use disposable test nodes. |
| Specs and tasks | Parse both example files in both encodings. Reject duplicate keys, foreign targets, conflicting alternatives and invalid generations. Assert no writes on validation or refusal. Verify replay, mixed outcomes, cancellation and timeout recovery. |
| Output | Compare snapshots for 40- and 120-column terminals, pipes, NO_COLOR, hostile names, empty results, 64-bit values, UTC conversion and secret redaction. Decode each JSON and YAML event. Cover every exit above. |
| Upgrade | Exercise wrong digest, interrupted transfer, final chunk, control-node sequencing, version verification, rollback and workload survival in a lab. |

### Implementation decisions beyond the current contracts

These are proposed client and daemon requirements. Do not expose the dependent commands until both sides pass integration tests.

1. The [bootstrap request](../../contracts/strata/v1/bootstrap.proto) requires NodeFacts on a fresh host. Share the daemon's local inventory and configuration reader in a Rust library. Do not guess port, API minor, capacity or probe results.
2. The [join contract](../../contracts/strata/v1/join.proto) uses `stratad join --token TOKEN` for [interactive discovery and confirmation](backup-recovery.md#mix-a-partition-and-a-whole-disk). Add `stratad join --token-file PATH --disk DEVICE` for automated handoff. Require a root-owned regular file with mode 0600, no symlink and one token line. Reject simultaneous token sources. The caller removes the file after use. Keep enrollment out of the administration socket.
3. The architecture calls for local image files. ImageImport currently specifies a source URL. Reserve `stratactl image import FILE --id ID --sha256 HEX` for local ingestion. Add a root-only client-streaming upload to NodeAdminService. First frame carries order metadata, task ID, image ID, expected size and digest. Subsequent frames carry up to 256 KiB each. Require EOF at the exact declared size. Stage privately on the destination filesystem, reject conflicts and digest mismatches, clean incomplete uploads and atomically publish only verified content. Return RunTaskResponse for tracking. Apply the same managed-mode confirmation as a create. Keep URL imports on OrderService.RunTask. Keep cold moves as separate source and destination tasks.
4. The activation response distinguishes preparing, aborted and enabled. Preserve the active ID via cluster status on a conflicting request. Confirm request replay and local OrderMeta term handling against the daemon in integration tests.
5. A node spec omits snapshot and image inventories. Task history is not authoritative inventory. MVP 1 snapshot and image operations take explicit IDs. Do not implement name lookup by scanning task results.
