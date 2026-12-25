use muninn_agent::{
    bind,
    server::{Server, load_keys},
};
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut addr = None;
    let mut allow_loopback = false;
    let mut server_id = None;
    let mut keys_file = None;
    let mut require_tailscale_whois = false;
    let mut allowed_peers = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
                .ok_or_else(|| format!("missing value for {arg}"))
        };
        match arg.as_str() {
            "--bind" => addr = Some(value()?.parse().map_err(|_| "expected IP:port")?),
            "--allow-loopback" => allow_loopback = true,
            "--server-id" => server_id = Some(value()?),
            "--keys-file" => keys_file = Some(value()?),
            "--require-whois" => require_tailscale_whois = true,
            "--allowed-peers" => {
                allowed_peers = value()?
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            }
            _ => return Err("invalid argument".into()),
        }
    }
    if require_tailscale_whois == allowed_peers.is_empty() {
        return Err("use --require-whois and --allowed-peers together".into());
    }
    let server = Server {
        server_id: server_id.ok_or("missing --server-id")?,
        keys: load_keys(keys_file.ok_or("missing --keys-file")?.as_ref())
            .map_err(|e| e.to_string())?,
        require_tailscale_whois,
        allowed_peers,
    };
    let listener =
        bind::bind(addr.ok_or("missing --bind")?, allow_loopback).map_err(|e| format!("{e:?}"))?;
    server.run(listener).map_err(|e| e.to_string())
}
