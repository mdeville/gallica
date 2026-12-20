//! The `mcp` command: the Model Context Protocol server of `gallica-mcp`, on
//! standard input and output or over HTTP.

use gallica_mcp::{Server, http, serve_stdio};

use crate::EXIT_USAGE;
use crate::cli::{Cli, McpArgs, load_settings};

/// Serves until the client leaves (standard input and output) or until
/// Ctrl-C (HTTP), and returns the exit code.
pub async fn run(cli: &Cli, args: &McpArgs) -> u8 {
    match serve(cli, args).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            EXIT_USAGE
        }
    }
}

async fn serve(cli: &Cli, args: &McpArgs) -> Result<(), String> {
    let (settings, _) = load_settings(cli)?;
    let server = Server::new(settings, cli.overrides.yes)?;
    let Some(addr) = args.listen else {
        return serve_stdio(server).await;
    };
    let token = http::token(args.token_file.as_deref())?;
    let mut running = http::start(server, addr, token, args.allowed_host.clone()).await?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => running.stop(),
        _ = running.stopped() => return Ok(()),
    }
    running.stopped().await;
    Ok(())
}
