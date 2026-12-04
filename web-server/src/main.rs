use anyhow::{bail, Context, Result};
use std::path::PathBuf;

#[tokio::main]
async fn main() -> Result<()> {
    let mut listen = "127.0.0.1:8090".to_owned();
    let mut receiver = "127.0.0.1:7355".to_owned();
    let mut config = default_config();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => listen = args.next().context("--listen requires HOST:PORT")?,
            "--receiver" => receiver = args.next().context("--receiver requires HOST:PORT")?,
            "--config" => config = args.next().context("--config requires a file path")?.into(),
            "--help" | "-h" => {
                println!("rtl-sdr-web [--listen 127.0.0.1:8090] [--receiver 127.0.0.1:7355] [--config FILE]\nSaved channels are stored in {} unless --config is given.\nIndependent web gateway; connect it to `rtl-sdr serve`. USB stays in the receiver process.", default_config().display());
                return Ok(());
            }
            _ => bail!("unknown option {arg}; use --help"),
        }
    }
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .context("bind web server")?;
    let store = rtl_sdr_web::Store::open(config.clone())
        .with_context(|| format!("read config {}", config.display()))?;
    let (gateway, bridge) = rtl_sdr_web::Gateway::start_with_store(receiver, store);
    println!("RTL-SDR browser console: http://{}", listener.local_addr()?);
    println!("Saved channels: {}", config.display());
    let stopping = gateway.clone();
    axum::serve(listener, rtl_sdr_web::app(gateway.clone()))
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            stopping.shutdown();
        })
        .await?;
    bridge.abort();
    Ok(())
}

fn default_config() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    match base {
        Some(base) => base.join("rtl-sdr").join("web.json"),
        None => PathBuf::from("rtl-sdr-web.json"),
    }
}
