use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

/// Doesn't implement Debug, so that the MQTT password can't be printed by mistake.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub socket: SocketConfig,
    pub mqtt: MqttConfig,
    pub zigbee: ZigbeeConfig,
    pub system: SystemConfig,
    pub history: HistoryConfig,
    pub sensors: Vec<SensorConfig>,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SocketConfig {
    pub path: PathBuf,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MqttConfig {
    pub host: String,
    pub port: u16,
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ZigbeeConfig {
    pub enabled: bool,
    pub base_topic: String,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SystemConfig {
    pub enabled: bool,
    pub period_s: u64,
    pub wifi_interface: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    pub hours: u32,
    pub max_points: usize, // per sensor
}

/// Where the values of a sensor come from. Handle a new source by adding it here.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Mqtt,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SensorConfig {
    pub id: String,
    pub name: Option<String>,
    #[allow(dead_code)] // only one for now
    pub source: Source,
    pub topic: String,
    /// The sensor is offline when nothing is received for this long
    pub timeout_s: u64,
    /// Name of the value → its key in the JSON payload
    pub fields: BTreeMap<String, String>,
}

impl Default for SocketConfig {
    fn default() -> Self {
        Self {
            path: "/run/pi-home/hub.sock".into(),
        }
    }
}

impl Default for MqttConfig {
    fn default() -> Self {
        Self {
            host: "localhost".into(),
            port: 1883,
            client_id: "pi-home-hub".into(),
            username: None,
            password: None,
        }
    }
}

impl Default for ZigbeeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            base_topic: "zigbee2mqtt".into(),
        }
    }
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            period_s: 5,
            wifi_interface: "wlan0".into(),
        }
    }
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            hours: 24,
            max_points: 10_000,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;

        Self::parse(&text).map_err(|err| format!("Invalid configuration {}: {err}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        // Only the message: the full error quotes the line, which may contain the password
        let config: Self = toml::from_str(text).map_err(|err| {
            let line = match err.span() {
                Some(span) => text[..span.start].matches('\n').count() + 1,
                None => 0,
            };
            format!("line {line}: {}", err.message())
        })?;

        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        let mut ids = HashSet::new();

        for sensor in &self.sensors {
            if sensor.id.is_empty() || !ids.insert(&sensor.id) {
                return Err(format!("empty or duplicate sensor id '{}'", sensor.id));
            }
            if sensor.fields.is_empty() {
                return Err(format!("sensor '{}' has no fields", sensor.id));
            }
            if sensor.topic.is_empty() || sensor.topic.contains(['+', '#']) {
                return Err(format!("sensor '{}' needs an exact topic", sensor.id));
            }
        }
        if self.system.period_s == 0 {
            return Err("system.period_s can't be 0".into());
        }
        if self.history.max_points == 0 {
            return Err("history.max_points can't be 0".into());
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_is_valid() {
        let config = Config::parse(include_str!("../hub.example.toml")).unwrap();

        assert_eq!(config.sensors[0].fields["temperature"], "htu_temp");
    }

    #[test]
    fn everything_has_a_default() {
        let config = Config::parse("").unwrap();

        assert_eq!(config.mqtt.port, 1883);
        assert!(config.zigbee.enabled);
    }

    #[test]
    fn rejects_mistakes() {
        let sensor = |id: &str, source: &str| {
            format!("[[sensors]]\nid='{id}'\nsource='{source}'\ntopic='t'\ntimeout_s=1\nfields={{a='b'}}\n")
        };

        assert!(Config::parse(&sensor("a", "mqtt")).is_ok());
        assert!(Config::parse(&(sensor("a", "mqtt") + &sensor("a", "mqtt"))).is_err());
        let err = Config::parse(&sensor("a", "i2c")).err().unwrap();
        assert!(err.contains("mqtt"));
        assert!(Config::parse("[mqtt]\nprot = 1883").is_err());
    }

    #[test]
    fn errors_do_not_show_the_password() {
        let err = Config::parse("[mqtt]\npassword = \"secret\" x")
            .err()
            .unwrap();

        assert!(err.starts_with("line 2"), "{err}");
        assert!(!err.contains("secret"), "{err}");
    }
}
