#!/usr/bin/env bash
# Invoked only by systemd in the disposable guest. Preserve the disk across boots.
set -euo pipefail
exec >/dev/console 2>&1
grep -q '^VERSION_ID="13"' /etc/os-release
test "$(cat /proc/1/comm)" = systemd
ARCH=$(cat /assets/arch)
TAG=$(cat /assets/tag)
test "$(dpkg --print-architecture)" = "$ARCH"
echo "Debian 13 $ARCH, $(uname -r), $(systemctl --version | head -1)"
trap 'journalctl -u stratad.service --no-pager -n 30 || true' ERR
ready() {
    for _ in {1..60}; do
        if systemctl is-active --quiet stratad.service && [[ -S /run/strata/strata.sock && -s /var/lib/strata/node.db ]]; then
            return 0
        fi
        sleep 1
    done
    return 1
}
preserved() {
    grep -qx '# retained' /etc/strata/strata.toml
    grep -qx keep /var/lib/strata/sentinel
    test "$(stat -c %i /var/lib/strata/node.db)" = "$(cat /assets/db-inode)"
    cmp "/assets/candidate/stratad-linux-$ARCH" /usr/local/bin/stratad
    test "$(/usr/local/bin/stratad --version)" = "stratad ${TAG#v}"
}
if [[ -f /assets/installed ]]; then
    systemctl is-enabled stratad.service
    ready
    preserved
    echo "STRATA_VM_OK $ARCH reboot"
    exit 0
fi
mock=$(mktemp -d)
trap 'rm -rf "$mock"' EXIT
# Replace only HTTPS transport. Require the exact versioned URL for each asset.
cat > "$mock/curl" <<'MOCK'
#!/usr/bin/env bash
set -eu
url=${!#}
[[ "$url" == "https://github.com/suppakorn-tae/strata/releases/download/$EXPECTED_TAG/"* ]]
cp "$ASSETS/${url##*/}" "${url##*/}"
MOCK
chmod +x "$mock/curl"
export PATH="$mock:$PATH"
export ASSETS=/assets/baseline EXPECTED_TAG=v0.0.0
test ! -e /usr/local/bin/stratad
sh "$ASSETS/install.sh" 2>"$mock/log" || { cat "$mock/log"; exit 1; }
cat "$mock/log"
grep -F "[OK] Strata v0.0.0 (linux/$ARCH) is active" "$mock/log"
if grep -q $'\033' "$mock/log"; then exit 1; fi
ready
original=$(systemctl show -p MainPID --value stratad.service)
stat -c %i /var/lib/strata/node.db > /assets/db-inode
echo '# retained' >> /etc/strata/strata.toml
echo keep > /var/lib/strata/sentinel
export ASSETS=/assets/candidate EXPECTED_TAG="$TAG"
for target in "$ASSETS/stratad-linux-$ARCH" "$ASSETS/SHA256SUMS" "$ASSETS/SHA256SUMS.sig"; do
    cp "$target" "$mock/clean"
    printf 'invalid' >> "$target"
    if sh "$ASSETS/install.sh" 2>"$mock/error"; then exit 1; fi
    grep -F '[ERROR]' "$mock/error"
    grep -F 'failed at step 3/5' "$mock/error"
    cp "$mock/clean" "$target"
    cmp "/assets/baseline/stratad-linux-$ARCH" /usr/local/bin/stratad
    test "$original" = "$(systemctl show -p MainPID --value stratad.service)"
done
NO_COLOR=1 sh "$ASSETS/install.sh" 2>"$mock/upgrade" || { cat "$mock/upgrade"; exit 1; }
cat "$mock/upgrade"
grep -F '[KEEP]' "$mock/upgrade"
ready
test "$original" != "$(systemctl show -p MainPID --value stratad.service)"
preserved
touch /assets/installed
sync
echo "STRATA_VM_OK $ARCH upgrade"
