use crate::rpc::framing::{read_framed_message, write_framed_message};
use crate::rpc::handlers::RpcSession;
use std::sync::Arc;
use tokio::io::BufReader;

pub async fn run_stdio_loop(session: Arc<RpcSession>) -> anyhow::Result<()> {
    let stdin = tokio::io::stdin();
    let mut reader = BufReader::new(stdin);
    let mut stdout = tokio::io::stdout();

    tracing::info!("kafuucheck --stdio RPC loop started");

    while let Some(payload) = read_framed_message(&mut reader).await? {
        tracing::debug!(bytes = payload.len(), "received stdio RPC frame");
        if let Some(reply) = session.dispatch(&payload).await {
            write_framed_message(&mut stdout, &reply).await?;
        }
    }

    tracing::info!("kafuucheck --stdio EOF reached; shutting down cleanly");
    Ok(())
}
