//! Devices handled by Zigbee2MQTT

use crate::protocol::{DeviceKind, Message, Values};
use serde_json::Value;
use std::collections::BTreeMap;

/// Bits of the `access` property of Zigbee2MQTT exposes
const ACCESS_SET: u64 = 0b010;

/// Longest time accepted by Zigbee2MQTT, in seconds
const MAX_PERMIT_JOIN: u8 = 254;

pub struct Device {
    name: String, // used in topics, can be changed by the user
    kind: DeviceKind,
    controllable: bool,
    available: Option<bool>, // None when availability is not enabled in Zigbee2MQTT
    on: Option<bool>,
    values: Values,
}

#[derive(Default)]
pub struct Zigbee {
    base: String,
    bridge_online: bool,
    permit_join_end: Option<i64>,
    devices: BTreeMap<String, Device>, // by IEEE address, which never changes
}

/// What to do after handling an MQTT message
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    /// Messages for the clients
    pub updates: Vec<String>,
    /// MQTT messages (topic, payload)
    pub publish: Vec<(String, String)>,
}

impl Zigbee {
    pub fn new(base_topic: &str) -> Self {
        Self {
            base: base_topic.to_string(),
            ..Default::default()
        }
    }

    pub fn topic_filter(&self) -> String {
        format!("{}/#", self.base)
    }

    pub fn is_online(&self) -> bool {
        self.bridge_online
    }

    /// All messages describing the current state
    pub fn messages(&self) -> Vec<String> {
        let mut messages = vec![self.status_message()];
        for (id, device) in &self.devices {
            messages.push(device.message(id, self.bridge_online));
        }
        messages
    }

    pub fn handle(&mut self, topic: &str, payload: &[u8]) -> Outcome {
        let Some(topic) = topic
            .strip_prefix(&self.base)
            .and_then(|t| t.strip_prefix('/'))
        else {
            return Outcome::default();
        };
        let Ok(json) = serde_json::from_slice::<Value>(payload) else {
            return Outcome::default();
        };

        match topic {
            "bridge/state" => self.set_online(json["state"] == "online"),
            "bridge/info" => self.handle_info(&json),
            "bridge/devices" => self.handle_devices(&json),
            _ if topic.starts_with("bridge/") => Outcome::default(),
            _ => self.handle_device(topic, &json),
        }
    }

    /// Also called when the connection to the broker is lost
    pub fn set_online(&mut self, online: bool) -> Outcome {
        if online == self.bridge_online {
            return Outcome::default();
        }
        self.bridge_online = online;

        Outcome {
            updates: self.messages(),
            // States may have changed in the meantime
            publish: if online { self.refresh() } else { Vec::new() },
        }
    }

    /// Requests of the device states, which are not retained by the broker
    pub fn refresh(&self) -> Vec<(String, String)> {
        let mut requests = Vec::new();
        for device in self.devices.values() {
            if device.controllable {
                let topic = format!("{}/{}/get", self.base, device.name);
                requests.push((topic, r#"{"state":""}"#.to_string()));
            }
        }
        requests
    }

    pub fn set(&self, id: &str, on: bool) -> Result<(String, String), String> {
        let device = self.devices.get(id).ok_or("unknown device")?;

        if !device.controllable {
            return Err("this device can't be controlled".to_string());
        }
        if !self.bridge_online {
            return Err("Zigbee2MQTT is offline".to_string());
        }

        let state = if on { "ON" } else { "OFF" };
        Ok((
            format!("{}/{}/set", self.base, device.name),
            format!(r#"{{"state":"{state}"}}"#),
        ))
    }

    pub fn permit_join(&self, seconds: u8) -> Result<(String, String), String> {
        if seconds > MAX_PERMIT_JOIN {
            return Err("devices can join for 254 s at most".to_string());
        }
        if !self.bridge_online {
            return Err("Zigbee2MQTT is offline".to_string());
        }

        Ok((
            format!("{}/bridge/request/permit_join", self.base),
            format!(r#"{{"time":{seconds}}}"#),
        ))
    }

    fn handle_info(&mut self, json: &Value) -> Outcome {
        let end = if json["permit_join"] == true {
            json["permit_join_end"].as_i64()
        } else {
            None
        };

        if end == self.permit_join_end {
            return Outcome::default();
        }
        self.permit_join_end = end;

        Outcome {
            updates: vec![self.status_message()],
            publish: Vec::new(),
        }
    }

    fn handle_devices(&mut self, json: &Value) -> Outcome {
        let Some(list) = json.as_array() else {
            return Outcome::default();
        };

        let mut devices = BTreeMap::new();
        for item in list {
            if item["type"] == "Coordinator" {
                continue;
            }
            let Some(id) = item["ieee_address"].as_str() else {
                continue;
            };
            let Some(name) = item["friendly_name"].as_str() else {
                continue;
            };
            let (kind, controllable) = capabilities(&item["definition"]["exposes"]);

            let mut device = Device {
                name: name.to_string(),
                kind,
                controllable,
                available: None,
                on: None,
                values: Values::new(),
            };
            // Keep what is known about it
            if let Some(old) = self.devices.get(id) {
                device.available = old.available;
                device.on = old.on;
                device.values = old.values.clone();
            }
            devices.insert(id.to_string(), device);
        }

        let mut updates = Vec::new();
        for id in self.devices.keys() {
            if !devices.contains_key(id) {
                updates.push(Message::DeviceRemoved { id: id.clone() }.to_line());
            }
        }
        for (id, device) in &devices {
            updates.push(device.message(id, self.bridge_online));
        }
        self.devices = devices;

        Outcome {
            updates,
            publish: self.refresh(),
        }
    }

    /// `<name>` or `<name>/availability`. Names may contain slashes.
    fn handle_device(&mut self, topic: &str, json: &Value) -> Outcome {
        let (name, is_availability) = match topic.strip_suffix("/availability") {
            Some(name) => (name, true),
            None => (topic, false),
        };
        let mut outcome = Outcome::default();

        // No device matches <name>/set and <name>/get, which are ignored
        for (id, device) in &mut self.devices {
            if device.name != name {
                continue;
            }

            let changed = if is_availability {
                device.update_availability(json)
            } else {
                device.update(json)
            };
            if changed {
                outcome.updates.push(device.message(id, self.bridge_online));
            }
        }

        outcome
    }

    fn status_message(&self) -> String {
        Message::Zigbee {
            online: self.bridge_online,
            permit_join_end: self.permit_join_end,
        }
        .to_line()
    }
}

impl Device {
    fn message(&self, id: &str, bridge_online: bool) -> String {
        Message::Device {
            id: id.to_string(),
            name: self.name.clone(),
            kind: self.kind,
            online: bridge_online && self.available != Some(false),
            controllable: self.controllable,
            on: self.on,
            values: self.values.clone(),
        }
        .to_line()
    }

    /// Return true if it changed.
    fn update_availability(&mut self, json: &Value) -> bool {
        let available = Some(json["state"] == "online");
        let changed = available != self.available;

        self.available = available;
        changed
    }

    /// Return true if something changed.
    fn update(&mut self, json: &Value) -> bool {
        let Some(fields) = json.as_object() else {
            return false;
        };
        let mut changed = false;

        if self.controllable {
            let on = match json["state"].as_str() {
                Some("ON") => Some(true),
                Some("OFF") => Some(false),
                _ => self.on,
            };
            if on != self.on {
                self.on = on;
                changed = true;
            }
        }

        for (name, value) in fields {
            // The link quality changes with every message, and is of no use to the clients
            if name == "linkquality" {
                continue;
            }
            if let Some(value) = value.as_f64() {
                let old = self.values.insert(name.clone(), value);
                if old != Some(value) {
                    changed = true;
                }
            }
        }

        changed
    }
}

/// Deduce the kind of a device from its description, and if it can be switched on and off.
fn capabilities(exposes: &Value) -> (DeviceKind, bool) {
    let Some(exposes) = exposes.as_array() else {
        return (DeviceKind::Other, false);
    };

    for expose in exposes {
        let kind = match expose["type"].as_str() {
            Some("switch") => DeviceKind::Switch,
            Some("light") => DeviceKind::Light,
            _ => continue,
        };

        let mut controllable = false;
        if let Some(features) = expose["features"].as_array() {
            for feature in features {
                let access = feature["access"].as_u64().unwrap_or(0);
                if feature["property"] == "state" && access & ACCESS_SET != 0 {
                    controllable = true;
                }
            }
        }

        return (kind, controllable);
    }

    (DeviceKind::Other, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PLUG: &str = "0x01";

    fn devices(name: &str) -> Vec<u8> {
        json!([
            {"type": "Coordinator", "ieee_address": "0x00", "friendly_name": "Coordinator"},
            {"type": "Router", "ieee_address": PLUG, "friendly_name": name, "definition": {
                "exposes": [
                    {"type": "numeric", "property": "power", "access": 1},
                    {"type": "switch", "features": [
                        {"type": "binary", "property": "state", "access": 7}
                    ]}
                ]
            }},
            {"type": "EndDevice", "ieee_address": "0x02", "friendly_name": "new", "definition": null}
        ])
        .to_string()
        .into_bytes()
    }

    fn zigbee() -> Zigbee {
        let mut zigbee = Zigbee::new("zigbee2mqtt");
        zigbee.handle("zigbee2mqtt/bridge/state", br#"{"state":"online"}"#);
        zigbee.handle("zigbee2mqtt/bridge/devices", &devices("room/lamp"));
        zigbee
    }

    fn parse(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn requests_states_of_controllable_devices() {
        let mut zigbee = Zigbee::new("zigbee2mqtt");
        let outcome = zigbee.handle("zigbee2mqtt/bridge/devices", &devices("lamp"));

        assert_eq!(outcome.updates.len(), 2);
        assert_eq!(
            outcome.publish,
            [("zigbee2mqtt/lamp/get".into(), r#"{"state":""}"#.into())]
        );
    }

    #[test]
    fn reports_changes_only() {
        let mut zigbee = zigbee();
        let payload = br#"{"state":"ON","power":12.5,"linkquality":80}"#;

        let outcome = zigbee.handle("zigbee2mqtt/room/lamp", payload);
        assert_eq!(
            parse(&outcome.updates[0]),
            json!({"type": "device", "id": PLUG, "name": "room/lamp", "kind": "switch",
                   "online": true, "controllable": true, "on": true, "values": {"power": 12.5}})
        );

        let payload = br#"{"state":"ON","power":12.5,"linkquality":90}"#;
        assert_eq!(
            zigbee.handle("zigbee2mqtt/room/lamp", payload),
            Outcome::default()
        );
        // Commands are seen too, being on the same topic tree
        assert_eq!(
            zigbee.handle("zigbee2mqtt/room/lamp/set", br#"{"state":"OFF"}"#),
            Outcome::default()
        );
    }

    #[test]
    fn commands_follow_the_current_name() {
        let mut zigbee = zigbee();
        zigbee.handle("zigbee2mqtt/room/lamp", br#"{"state":"ON"}"#);

        let outcome = zigbee.handle("zigbee2mqtt/bridge/devices", &devices("desk"));
        assert_eq!(parse(&outcome.updates[0])["on"], true);

        assert_eq!(
            zigbee.set(PLUG, false),
            Ok(("zigbee2mqtt/desk/set".into(), r#"{"state":"OFF"}"#.into()))
        );
        assert!(zigbee.set("0x02", true).is_err());
        assert!(zigbee.set("0x03", true).is_err());
    }

    #[test]
    fn handles_removal_and_disconnection() {
        let mut zigbee = zigbee();

        let outcome = zigbee.handle(
            "zigbee2mqtt/room/lamp/availability",
            br#"{"state":"offline"}"#,
        );
        assert_eq!(parse(&outcome.updates[0])["online"], false);

        zigbee.set_online(false);
        assert!(zigbee.set(PLUG, true).is_err());
        assert!(zigbee.permit_join(60).is_err());

        let outcome = zigbee.handle("zigbee2mqtt/bridge/devices", b"[]");
        assert_eq!(
            parse(&outcome.updates[0]),
            json!({"type": "device_removed", "id": PLUG})
        );
    }

    #[test]
    fn limits_permit_join() {
        let zigbee = zigbee();

        assert!(zigbee.permit_join(0).is_ok());
        assert!(zigbee.permit_join(254).is_ok());
        assert!(zigbee.permit_join(255).is_err());
    }

    #[test]
    fn follows_permit_join() {
        let mut zigbee = zigbee();

        let info = br#"{"permit_join":true,"permit_join_end":1234}"#;
        let outcome = zigbee.handle("zigbee2mqtt/bridge/info", info);
        assert_eq!(parse(&outcome.updates[0])["permit_join_end"], 1234);

        let info = br#"{"permit_join":false,"permit_join_end":1234}"#;
        let outcome = zigbee.handle("zigbee2mqtt/bridge/info", info);
        assert_eq!(parse(&outcome.updates[0])["permit_join_end"], Value::Null);
    }
}
