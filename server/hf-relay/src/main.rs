//! The `hf-relay` binary: `hf-relay --config <file.toml>`.
#![allow(clippy::print_stdout)]

use std::time::Duration;

use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};

/// Ends when the system asks the relay to stop (SIGTERM).
async fn stop() {
    #[cfg(unix)]
    if let Ok(mut term) = signal(SignalKind::terminate()) {
        term.recv().await;
        return;
    }
    std::future::pending::<()>().await;
}

fn start() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let file = match (args.next().as_deref(), args.next()) {
        (Some("--config"), Some(path)) => {
            std::fs::read_to_string(path).map_err(|_| "cannot read the config file")?
        }
        (None, _) => String::new(),
        _ => return Err("usage: hf-relay [--config <file.toml>]".into()),
    };
    let config = Config::load(&file, std::env::vars())?;
    if config.dev {
        println!("hf-relay: development mode, keys not in the configuration are random");
    }
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let listener = TcpListener::bind(config.listen)
            .await
            .map_err(|_| "cannot listen on the configured address")?;
        let state = State::new(config, Clock::default()).map_err(|e| e.to_string())?;
        let hour = Duration::from_hours(1);
        let counters = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + hour, hour);
            loop {
                tick.tick().await;
                println!("{}", counters.counters.take_line());
            }
        });
        println!("hf-relay listening");
        hf_relay::serve_until(listener, state, stop())
            .await
            .map_err(|e| e.to_string())
    })
}

fn main() {
    if let Err(message) = start() {
        eprintln!("hf-relay: {message}");
        std::process::exit(1);
    }
}
