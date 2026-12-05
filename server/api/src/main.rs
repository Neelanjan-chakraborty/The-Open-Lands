#[tokio::main]
async fn main() {
    if let Err(error) = tol_api::run().await {
        eprintln!("The Open Lands API failed to start: {error:#}");
        std::process::exit(1);
    }
}
