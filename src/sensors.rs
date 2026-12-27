use crate::{
    config::{HistoryConfig, SensorConfig},
    history::History,
    protocol::{Message, Reading, Values},
};
use serde_json::Value;
use std::time::{Duration, Instant};

pub struct Sensor {
    config: SensorConfig,
    last: Option<Reading>,
    last_seen: Instant, // not affected by clock changes
    online: bool,
    history: History,
}

impl Sensor {
    pub fn new(config: SensorConfig, history: HistoryConfig) -> Self {
        Self {
            config,
            last: None,
            last_seen: Instant::now(),
            online: false,
            history: History::new(i64::from(history.hours) * 3_600_000, history.max_points),
        }
    }

    pub fn id(&self) -> &str {
        &self.config.id
    }

    pub fn topic(&self) -> &str {
        &self.config.topic
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// Record the values found in a payload. Return false if there are none, as fields of a
    /// failed sensor are left out by the nodes.
    pub fn update(&mut self, payload: &Value, ts: i64) -> bool {
        let mut values = Values::new();
        for (name, key) in &self.config.fields {
            if let Some(value) = payload[key].as_f64() {
                values.insert(name.clone(), value);
            }
        }

        if values.is_empty() {
            return false;
        }

        let reading = Reading { ts, values };
        self.history.push(reading.clone());
        self.last = Some(reading);
        self.last_seen = Instant::now();
        self.online = true;
        true
    }

    /// Return true if the sensor just went offline.
    pub fn check_timeout(&mut self) -> bool {
        let expired = self.last_seen.elapsed() > Duration::from_secs(self.config.timeout_s);

        if self.online && expired {
            self.online = false;
            return true;
        }
        false
    }

    pub fn message(&self) -> String {
        let name = self.config.name.as_ref().unwrap_or(&self.config.id);
        let (ts, values) = match &self.last {
            Some(reading) => (Some(reading.ts), reading.values.clone()),
            None => (None, Values::new()),
        };

        Message::Sensor {
            id: self.config.id.clone(),
            name: name.clone(),
            online: self.online,
            ts,
            values,
        }
        .to_line()
    }
}
