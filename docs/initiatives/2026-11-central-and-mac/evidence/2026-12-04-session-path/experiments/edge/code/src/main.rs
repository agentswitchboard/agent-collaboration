//! Throwaway QUIC transport experiment: sender (server), receiver (client), userland UDP relay.
//! All payloads are synthetic. Loopback only.
mod carriage;
mod prio;
mod demand;
mod edge;
mod common;
mod recv;
mod relay;
mod send;

fn main() -> anyhow::Result<()> {
    let (cmd, args) = common::Args::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build()?;
    rt.block_on(async move {
        match cmd.as_str() {
            "relay" => relay::run(args).await,
            "send" => send::run(args).await,
            "recv" => recv::run(args).await,
            "csend" => carriage::send(args).await,
            "crecv" => carriage::recv(args).await,
            "psend" => prio::send(args).await,
            "precv" => prio::recv(args).await,
            "dsend" => demand::send(args).await,
            "drecv" => demand::recv(args).await,
            "esend" => edge::send(args).await,
            "erecv" => edge::recv(args).await,
            other => anyhow::bail!("unknown subcommand {other}"),
        }
    })
}
