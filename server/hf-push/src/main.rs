//! The `hf-push` binary: `hf-push --config <file.toml>`, or `hf-push keys ...` (see `KEYS.md`).
#![allow(clippy::print_stdout)]

mod keys_cli;

use std::sync::Arc;

use hf_push::config::Config;
use hf_push::{Service, build, log_subscriber, serve};
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};

/// Ends when the system asks the service to stop (SIGTERM).
async fn stop() {
    #[cfg(unix)]
    if let Ok(mut term) = signal(SignalKind::terminate()) {
        term.recv().await;
        return;
    }
    std::future::pending::<()>().await;
}

fn start() -> Result<(), String> {
    // `reqwest` is built with `rustls-no-provider`, so the TLS provider must be installed here:
    // hf-push makes HTTPS requests to APNs and FCM. The deprecation is only about missing
    // post-quantum key exchange, which those services do not need.
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| "cannot install the TLS provider")?;
    let mut args = std::env::args().skip(1);
    let file = match (args.next().as_deref(), args.next()) {
        (Some("--config"), Some(path)) => {
            std::fs::read_to_string(path).map_err(|_| "cannot read the config file")?
        }
        _ => return Err("usage: hf-push --config <file.toml>".into()),
    };
    let config = Config::load(&file)?;
    tracing::subscriber::set_global_default(log_subscriber(std::io::stderr))
        .map_err(|_| "cannot set up logging")?;
    let built = build(&config)?;
    if let Some(recipient) = &built.dev_recipient {
        println!("hf-push: development mode, random wake-token key 1, recipient {recipient}");
    }
    if built.auth.is_none() {
        println!(
            "hf-push: development mode, requests are not authenticated (no relay_secret_file)"
        );
    }
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let listener = TcpListener::bind(config.listen)
            .await
            .map_err(|_| "cannot listen on the configured address")?;
        let service = Arc::new(Service::new(
            built.secrets,
            built.providers,
            built.auth,
            config.max_tracked,
        ));
        tracing::info!("hf-push listening");
        serve(listener, service, stop())
            .await
            .map_err(|e| e.to_string())
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = if args.first().map(String::as_str) == Some("keys") {
        keys_cli::run(&args[1..])
    } else {
        start()
    };
    if let Err(message) = result {
        eprintln!("hf-push: {message}");
        std::process::exit(1);
    }
}
