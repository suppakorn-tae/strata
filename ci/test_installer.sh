#!/usr/bin/env bash
# Disposable CI hosts only. Exercise the release installer against local signed assets.
set -euo pipefail
assets=$1
export assets
mock=$(mktemp -d)
trap 'rm -rf "$mock"' EXIT
cat > "$mock/curl" <<'MOCK'
#!/usr/bin/env bash
set -eu
url=${!#}
[[ "$url" == "https://github.com/suppakorn-tae/strata/releases/download/$TAG/"* ]]
cp "$assets/${url##*/}" "${url##*/}"
MOCK
chmod +x "$mock/curl"
export PATH="$mock:$PATH"
if [[ -e /.dockerenv ]]; then
    grep -q '^VERSION_ID="13"' /etc/os-release
    # Docker has no systemd PID 1. Validate the unit and start the daemon directly.
    ln -s /bin/true "$mock/systemctl"
fi
asset="$assets/stratad-linux-$ARCH"
cp "$asset" "$mock/original"
for target in "$asset" "$assets/SHA256SUMS" "$assets/SHA256SUMS.sig"; do
    cp "$target" "$mock/clean"
    printf 'invalid' >> "$target"
    if sh "$assets/install.sh" 2>"$mock/error"; then exit 1; fi
    grep -F '[ERROR]' "$mock/error"
    grep -F 'failed at step 3/5' "$mock/error"
    cp "$mock/clean" "$target"
    test ! -e /usr/local/bin/stratad
done
sh "$assets/install.sh" 2>"$mock/log" || { cat "$mock/log"; exit 1; }
cat "$mock/log"
grep -F "[OK] Strata $TAG (linux/$ARCH) is active" "$mock/log"
if grep -q $'\033' "$mock/log"; then exit 1; fi
test "$(/usr/local/bin/stratad --version)" = "stratad ${TAG#v}"
if [[ -e /.dockerenv ]]; then
    systemd-analyze verify /etc/systemd/system/stratad.service
    mkdir -p /var/lib/strata /run/strata
    /usr/local/bin/stratad &
    pid=$!
fi
for _ in {1..30}; do
    [[ -S /run/strata/strata.sock ]] && break
    sleep 1
done
test -S /run/strata/strata.sock
test -s /var/lib/strata/node.db
if [[ -e /.dockerenv ]]; then
    kill -INT "$pid"
    wait "$pid"
fi
echo '# retained' >> /etc/strata/strata.toml
echo keep > /var/lib/strata/sentinel
NO_COLOR=1 sh "$assets/install.sh" 2>"$mock/upgrade" || { cat "$mock/upgrade"; exit 1; }
grep -F '[KEEP]' "$mock/upgrade"
grep -qx '# retained' /etc/strata/strata.toml
grep -qx keep /var/lib/strata/sentinel
cmp "$mock/original" /usr/local/bin/stratad
