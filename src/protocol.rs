//! Messages exchanged on the socket, described in docs/PROTOCOL.md

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

pub const VERSION: u32 = 1;

pub type Values = BTreeMap<String, f64>;

/// Unix time in ms
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reading {
    pub ts: i64,
    pub values: Values,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Wifi {
    pub connected: bool,
    pub ssid: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SystemInfo {
    pub ts: i64,
    pub ip: Option<String>,
    pub wifi: Wifi,
    pub cpu_temp: Option<f64>,
    pub cpu_load: Option<f64>,
    pub ram_total_mb: Option<u64>,
    pub ram_used_percent: Option<f64>,
    pub uptime_s: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Switch,
    Light,
    Other,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        protocol: u32,
    },
    Sensor {
        id: String,
        name: String,
        online: bool,
        ts: Option<i64>,
        values: Values,
    },
    System(SystemInfo),
    Zigbee {
        online: bool,
        permit_join_end: Option<i64>,
    },
    Device {
        id: String,
        name: String,
        kind: DeviceKind,
        online: bool,
        controllable: bool,
        on: Option<bool>,
        values: Values,
    },
    DeviceRemoved {
        id: String,
    },
    Ready,
    Result {
        req: Option<u64>,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        readings: Option<Vec<Reading>>,
    },
}

impl Message {
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).expect("messages are serializable")
    }
}

#[derive(Debug, Deserialize)]
pub struct Request {
    pub req: Option<u64>,
    #[serde(flatten)]
    pub command: Command,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    Subscribe,
    Set {
        device: String,
        on: bool,
    },
    Refresh,
    PermitJoin {
        seconds: u8,
    },
    History {
        sensor: String,
        #[serde(default)]
        since: i64,
        #[serde(default = "default_max_points")]
        max_points: usize,
    },
}

fn default_max_points() -> usize {
    1000
}
