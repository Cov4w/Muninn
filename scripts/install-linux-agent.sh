#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
config=/etc/gear-server-trace
install -D -m 755 "${1:-$root/target/release/gst-agent}" /usr/local/bin/gst-agent
install -d -m 700 "$config"
umask 077
set -C
if [[ ! -e "$config/agent.env" && ! -L "$config/agent.env" ]]; then
    cat > "$config/agent.env" <<'EOF'
# Replace with the server's Tailscale IPv4 address and the Mac's exact Node.Name or StableID.
GST_BIND=100.64.0.2:19480
GST_SERVER_ID=cova_linux
GST_ALLOWED_PEERS=replace-with-mac-stable-id
EOF
fi
if [[ ! -e "$config/keys.txt" && ! -L "$config/keys.txt" ]]; then
    echo '# One device per line: mac01=<64 hex characters>' > "$config/keys.txt"
fi
install -m 644 "$root/scripts/gst-agent.service" /etc/systemd/system/gst-agent.service
systemctl daemon-reload
echo "Configure $config/agent.env and $config/keys.txt, then run:"
echo '  sudo systemctl enable --now gst-agent.service'
echo '  sudo systemctl restart gst-agent.service  # if already running'
