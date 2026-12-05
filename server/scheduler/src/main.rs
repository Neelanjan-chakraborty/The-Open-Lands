#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    tracing::info!("tol-scheduler foundation started");
    tokio::signal::ctrl_c().await?;
    Ok(())
}
