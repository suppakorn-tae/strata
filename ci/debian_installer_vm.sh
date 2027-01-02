#!/usr/bin/env bash
# Build a Debian filesystem with Docker, then boot its own kernel and systemd in QEMU.
set -euo pipefail
assets=$1
case "$ARCH" in
    amd64) package="qemu-system-x86"; console=ttyS0; qemu=(qemu-system-x86_64 -machine q35 -cpu max) ;;
    arm64) package="qemu-system-arm"; console=ttyAMA0; qemu=(qemu-system-aarch64 -machine virt -cpu max) ;;
    *) exit 1 ;;
esac
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends "$package" e2fsprogs
work=$(mktemp -d)
root=$work/root
mkdir "$root"
container=$(docker create -e ARCH debian:13-slim bash -ec '
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y --no-install-recommends systemd-sysv openssl initramfs-tools "linux-image-cloud-$ARCH"
    apt-get clean
    rm -f /usr/sbin/policy-rc.d
    : > /etc/machine-id
    printf "strata-ci\n" > /etc/hostname
')
trap 'docker rm -f "$container" >/dev/null' EXIT
docker start -a "$container"
docker export "$container" | sudo tar -xf - -C "$root"
sudo cp -r "$assets" "$root/assets"
sudo install -m 755 ci/test_installer.sh "$root/usr/local/sbin/strata-test"
sudo tee "$root/etc/systemd/system/strata-test.service" >/dev/null <<'UNIT'
[Unit]
Description=Check installation on a disposable guest
After=stratad.service
SuccessAction=poweroff
FailureAction=poweroff
[Service]
Type=simple
ExecStart=/usr/local/sbin/strata-test
StandardOutput=journal+console
StandardError=journal+console
UNIT
sudo mkdir -p "$root/etc/systemd/system/multi-user.target.wants"
sudo ln -s ../strata-test.service "$root/etc/systemd/system/multi-user.target.wants/strata-test.service"
sudo cp "$root"/boot/vmlinuz-* "$work/kernel"
sudo cp "$root"/boot/initrd.img-* "$work/initrd"
sudo chmod 644 "$work/kernel" "$work/initrd"
truncate -s 4G "$work/disk"
sudo mkfs.ext4 -q -F -d "$root" "$work/disk"
# The VM has no network, credentials or writable host shares.
boot() {
    timeout 600 "${qemu[@]}" -m 2048 -smp 2 -no-reboot -display none -serial stdio -nic none \
        -device virtio-rng-pci -kernel "$work/kernel" -initrd "$work/initrd" \
        -drive "file=$work/disk,format=raw,if=virtio" \
        -append "root=/dev/vda rw console=$console panic=1 systemd.unit=multi-user.target" \
        | tee "$work/console"
    grep -Fq "STRATA_VM_OK $ARCH $1" "$work/console"
}
boot upgrade
boot reboot
