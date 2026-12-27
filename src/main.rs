mod config;
mod history;
mod hub;
mod mqtt;
mod protocol;
mod sensors;
mod server;
mod system;
mod zigbee;

use config::Config;
use hub::Hub;
use std::{path::Path, process::ExitCode, sync::Arc, time::Duration};
use tokio::signal::unix::{signal, SignalKind};

const DEFAULT_CONFIG_FILE: &str = "/etc/pi-home/hub.toml";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config_file = std::env::args()
        .nth(1)
        .unwrap_or(DEFAULT_CONFIG_FILE.to_string());
    let config = Config::load(Path::new(&config_file))?;

    let (mqtt_client, mqtt_events) = mqtt::connect(&config.mqtt);
    let hub = Arc::new(Hub::new(&config, mqtt_client));

    let socket = config.socket.path;
    let listener = server::listen(&socket)
        .await
        .map_err(|err| format!("Failed to listen on {}: {err}", socket.display()))?;
    println!("Listening on {}", socket.display());

    tokio::spawn(server::run(listener, hub.clone()));
    tokio::spawn(mqtt::run(mqtt_events, hub.clone()));
    if config.system.enabled {
        tokio::spawn(system::run(config.system, hub.clone()));
    }
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            hub.check_timeouts();
        }
    });

    let mut terminate = signal(SignalKind::terminate()).map_err(|err| err.to_string())?;
    tokio::select! {
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }

    let _ = std::fs::remove_file(&socket);
    Ok(())
}
