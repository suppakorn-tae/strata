#!/bin/sh
# The release builder embeds the immutable tag and Ed25519 public key.
set -eu

install_strata() {
    tag='@TAG@'
    base="https://github.com/suppakorn-tae/strata/releases/download/$tag"
    [ "$(id -u)" = 0 ] || { echo "Run as root" >&2; exit 1; }
    case "$(uname -sm)" in
        "Linux x86_64") arch=amd64 ;;
        "Linux aarch64") arch=arm64 ;;
        *) echo "Requires Linux x86_64 or aarch64" >&2; exit 1 ;;
    esac
    for tool in curl openssl sha256sum systemctl; do
        command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }
    done
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    cd "$tmp"
    cat > public.pem <<'PEM'
@PUBLIC_KEY@
PEM
    asset="stratad-linux-$arch"
    for file in SHA256SUMS SHA256SUMS.sig "$asset"; do
        curl -q --proto '=https' --proto-redir '=https' -fsSL --retry 3 -o "$file" "$base/$file"
    done
    openssl pkeyutl -verify -rawin -pubin -inkey public.pem -in SHA256SUMS -sigfile SHA256SUMS.sig
    awk -v name="$asset" '$2 == name {print $1 "  " name; n++} END {exit n != 1}' SHA256SUMS > expected
    sha256sum --check expected
    chmod 700 "$asset"
    [ "$(./"$asset" --version)" = "stratad ${tag#v}" ] || { echo "Version mismatch" >&2; exit 1; }

    install -d /usr/local/bin
    if [ ! -d /etc/strata ]; then install -d -m 0755 /etc/strata; fi
    if [ ! -e /etc/strata/strata.toml ] && [ ! -L /etc/strata/strata.toml ]; then
        echo 'state_dir = "/var/lib/strata"' > strata.toml
        install -m 0644 strata.toml /etc/strata/strata.toml
    fi
    cat > stratad.service <<'UNIT'
[Unit]
Description=Strata node daemon
After=local-fs.target

[Service]
Type=exec
DynamicUser=yes
StateDirectory=strata
StateDirectoryMode=0700
RuntimeDirectory=strata
RuntimeDirectoryMode=0750
ExecStart=/usr/local/bin/stratad --config /etc/strata/strata.toml
KillSignal=SIGINT
Restart=on-failure
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
UNIT
    install -m 0644 stratad.service /etc/systemd/system/stratad.service
    next=$(mktemp /usr/local/bin/.stratad.XXXXXXXX)
    install -m 0755 "$asset" "$next"
    mv -fT "$next" /usr/local/bin/stratad
    systemctl daemon-reload
    systemctl enable stratad.service
    systemctl restart stratad.service
    systemctl is-active --quiet stratad.service
}
install_strata
