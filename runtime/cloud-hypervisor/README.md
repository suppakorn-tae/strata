# Cloud Hypervisor

The version file and SHA256SUMS pin the static VMM and ch-remote pair from the [upstream release](https://github.com/cloud-hypervisor/cloud-hypervisor/releases/tag/v55.0). Use the target Linux host architecture. Both are required for this verification step.

From the repository root, list artifact URLs, download both to a staging directory under their original names, then verify them before installation.

```sh
python3 runtime/cloud-hypervisor/verify.py x86_64
python3 runtime/cloud-hypervisor/verify.py x86_64 /path/to/staging
```

Use aarch64 for ARM64. Update the version, release link and four upstream asset digests together. Run boot, console, disk and restart tests on Linux/KVM before certifying a host. The checksum check alone does not establish guest compatibility. Guest firmware selection remains open.
