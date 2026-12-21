# Host CPU protection

On cgroup v2, the CPU controller distributes available CPU time among active siblings. The [systemd CPUWeight setting](https://man7.org/linux/man-pages/man5/systemd.resource-control.5.html) accepts integers from 1 through 10000. These defaults work in both standalone and managed installations.

| NodeConfig field | Slice | Default | Members |
| --- | --- | ---: | --- |
| `control_plane_cpu_weight` | `control.slice` | 300 | `strata.service` and the leader's `nephos.service` |
| `system_cpu_weight` | `system.slice` | 200 | Host services in the system slice |
| `workload_cpu_weight` | `strata.slice` | 100 | All VM, microVM and container units together |

The weights apply to each group as a whole. The system slice change affects other host services. Other siblings such as `user.slice` may compete too. Idle groups leave capacity for active ones. Weights provide neither a fixed CPU allocation nor a latency guarantee.

## Provision a node

Run from the Strata checkout during installation, before starting services. Set `Slice=strata.slice` on each workload unit or scope. The generator writes only its own drop-ins, leaving service definitions and unrelated overrides in place.

```sh
sudo python3 runtime/systemd/cpu_policy.py /etc/systemd/system
sudo systemctl daemon-reload
```

For overrides, pass `--policy weights.json` with a JSON object containing only the weight fields above. For example, `{"control_plane_cpu_weight":400}` sets the other two weights to their defaults. Use a staging directory in place of `/etc/systemd/system` for image builds or offline checks. Replacing a service's slice assignment takes effect on its next start. This tool does not restart services.

Managed installations should extract the three fields from the latest committed NodeConfig. Validate them together before installing any changes. The installer runs independently of the daemon. Automated node reconciliation remains pending.

## Verify a running installation

```sh
systemctl show strata.service -p Slice
systemctl show control.slice system.slice strata.slice -p Id -p CPUWeight
cat /sys/fs/cgroup/{control,system,strata}.slice/cpu.weight
```

Check active slices only. On the leader, also check `nephos.service` for membership in `control.slice`. If the controller files are missing, check cgroup v2 CPU controller availability and parent settings.
