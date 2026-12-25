#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
config=/etc/muninn
install -D -m 755 "${1:-$root/target/release/muninn-agent}" /usr/local/bin/muninn-agent
install -d -m 700 "$config"
umask 077
set -C
if [[ ! -e "$config/agent.env" && ! -L "$config/agent.env" ]]; then
    cat > "$config/agent.env" <<'EOF'
# Replace with the server's Tailscale IPv4 address and the Mac's exact Node.Name or StableID.
MUNINN_BIND=100.64.0.2:19480
MUNINN_SERVER_ID=my-linux-server
MUNINN_ALLOWED_PEERS=replace-with-mac-stable-id
EOF
fi
if [[ ! -e "$config/keys.txt" && ! -L "$config/keys.txt" ]]; then
    echo '# One device per line: mac01=<64 hex characters>' > "$config/keys.txt"
fi
install -m 644 "$root/scripts/muninn-agent.service" /etc/systemd/system/muninn-agent.service
systemctl daemon-reload
echo "Configure $config/agent.env and $config/keys.txt, then run:"
echo '  sudo systemctl enable --now muninn-agent.service'
echo '  sudo systemctl restart muninn-agent.service  # if already running'
