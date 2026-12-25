use gst_agent::bind::bind;
fn main() -> Result<(), String> {
    let mut allow_loopback = false;
    let mut address = None;
    for arg in std::env::args().skip(1) {
        if arg == "--allow-loopback" {
            allow_loopback = true
        } else {
            address = Some(arg.parse().map_err(|_| "expected IP:port")?)
        }
    }
    let addr = address
        .or_else(|| allow_loopback.then(|| "127.0.0.1:0".parse().unwrap()))
        .ok_or("provide a Tailscale IP:port or --allow-loopback for a local bind check")?;
    let listener = bind(addr, allow_loopback).map_err(|e| format!("{e:?}"))?;
    println!(
        "Bound {}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    Ok(())
}
