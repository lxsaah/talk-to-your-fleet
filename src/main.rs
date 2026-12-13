mod contracts;
mod fleet;
mod node;
use anyhow::Result;
use std::io::Read;
#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [flag, name, path, version, generation, address] = args.as_slice() {
        anyhow::ensure!(flag == "--node", "expected --node");
        // A private stdin pipe closes even if the supervisor dies unexpectedly.
        std::thread::spawn(|| {
            let _ = std::io::stdin().read(&mut [0]);
            std::process::exit(0)
        });
        return node::run(name, path, version.parse()?, generation.parse()?, address).await;
    }
    anyhow::ensure!(args.is_empty(), "run without arguments");
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = fleet::run() => result,
        result = tokio::signal::ctrl_c() => Ok(result?),
        _ = terminate.recv() => Ok(())
    }
}
