use std::{env, net::SocketAddr, process::ExitCode};
use tokio::net::TcpListener;
use work_pair_bridge::{DEFAULT_PATH, serve};

fn setting(name: &str, default: &str) -> Result<String, &'static str> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => Ok(default.into()),
        Err(_) => Err("invalid broker configuration"),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("work-pair-bridge: {reason}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), &'static str> {
    let bind: SocketAddr = setting("RPI_WORK_BRIDGE_BIND", "127.0.0.1:13034")?
        .parse()
        .map_err(|_| "invalid RPI_WORK_BRIDGE_BIND")?;
    let path = setting("RPI_WORK_BRIDGE_PATH", DEFAULT_PATH)?;
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|_| "cannot bind broker listener")?;
    serve(listener, &path)
        .await
        .map_err(|_| "invalid broker path")
}
