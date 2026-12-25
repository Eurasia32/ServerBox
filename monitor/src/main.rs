// See lib.rs: deep ntex service generics exceed the default query depth
#![recursion_limit = "256"]

use anyhow::Result;
use server_box_monitor::cli::{build_cli, handle_matches};

fn main() -> Result<()> {
    // Load .env file into private memory: its secrets never go into std::env
    server_box_monitor::core::config::load_dotenv();
    // SAFETY: nothing has started a thread yet.
    unsafe { server_box_monitor::core::config::export_ambient() };
    run()
}

#[ntex::main]
async fn run() -> Result<()> {
    // Initialize tracing using process RUST_LOG or private .env RUST_LOG
    let env_filter = server_box_monitor::core::config::env_var("RUST_LOG")
        .and_then(|spec| tracing_subscriber::EnvFilter::try_new(spec).ok())
        .unwrap_or_else(|| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(env_filter).init();
    
    // Parse CLI arguments
    let matches = build_cli().get_matches();
    
    // Handle the CLI command
    handle_matches(matches).await?;
    
    Ok(())
}
