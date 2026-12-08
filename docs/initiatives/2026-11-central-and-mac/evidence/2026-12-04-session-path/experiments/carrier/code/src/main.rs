//! Carrier comparison (4 Dec 2026): how a replaceable live-text preview crosses one QUIC connection.
//! Sender = machine (QUIC server). Receiver = device gateway (QUIC client). Userland UDP relay between.
//! All payloads are synthetic numbered filler. Loopback only.
mod carrier;
mod carrier_recv;
mod carrier_send;
mod common;
mod prio;
mod relay;

fn main() -> anyhow::Result<()> {
    let (cmd, args) = common::Args::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build()?;
    rt.block_on(async move {
        match cmd.as_str() {
            "relay" => relay::run(args).await,
            "xsend" => carrier::send(args).await,
            "xrecv" => carrier::recv(args).await,
            other => anyhow::bail!("unknown subcommand {other}"),
        }
    })
}
