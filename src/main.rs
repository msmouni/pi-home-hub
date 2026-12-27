mod config;
mod history;
mod protocol;
mod sensors;
mod zigbee;

use config::Config;
use std::{path::Path, process::ExitCode};

const DEFAULT_CONFIG_FILE: &str = "/etc/pi-home/hub.toml";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let config_file = std::env::args()
        .nth(1)
        .unwrap_or(DEFAULT_CONFIG_FILE.to_string());
    Config::load(Path::new(&config_file))?;

    Ok(())
}
