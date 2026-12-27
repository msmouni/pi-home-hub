use crate::{
    config::Config,
    protocol::{now_ms, Command, Message, Reading, SystemInfo, VERSION},
    sensors::Sensor,
    zigbee::{Outcome, Zigbee},
};
use rumqttc::{AsyncClient, QoS};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::{mpsc, Notify};

/// Messages waiting to be sent to a client. It is disconnected when it can't keep up.
const CLIENT_QUEUE_SIZE: usize = 256;

const MAX_HISTORY_POINTS: usize = 5000;

/// Current state of everything, and the clients to tell about its changes.
pub struct Hub {
    state: Mutex<State>,
    mqtt: AsyncClient,
}

struct State {
    sensors: Vec<Sensor>,
    zigbee: Option<Zigbee>, // None when disabled
    system: Option<SystemInfo>,
    subscribers: Vec<Client>,
}

#[derive(Clone)]
pub struct Client {
    id: u64,
    queue: mpsc::Sender<String>,
    /// Notified when the client has to be disconnected
    pub kicked: Arc<Notify>,
}

impl Client {
    /// The id has to be different for each client.
    pub fn new(id: u64) -> (Self, mpsc::Receiver<String>) {
        let (queue, receiver) = mpsc::channel(CLIENT_QUEUE_SIZE);
        let client = Self {
            id,
            queue,
            kicked: Arc::new(Notify::new()),
        };

        (client, receiver)
    }

    /// Never blocks. Return false if the client is gone or too slow.
    pub fn send(&self, line: String) -> bool {
        let sent = self.queue.try_send(line).is_ok();
        if !sent {
            self.kicked.notify_one();
        }
        sent
    }
}

impl State {
    /// Send messages to all the subscribers, and forget those that can't receive them.
    fn broadcast(&mut self, updates: Vec<String>) {
        for update in updates {
            self.subscribers
                .retain(|client| client.send(update.clone()));
        }
    }

    fn snapshot(&self) -> String {
        let mut lines = vec![Message::Hello { protocol: VERSION }.to_line()];

        for sensor in &self.sensors {
            lines.push(sensor.message());
        }
        if let Some(zigbee) = &self.zigbee {
            lines.extend(zigbee.messages());
        }
        if let Some(system) = &self.system {
            lines.push(Message::System(system.clone()).to_line());
        }
        lines.push(Message::Ready.to_line());

        lines.join("\n")
    }

    fn update_sensors(&mut self, topic: &str, payload: &[u8]) {
        if !self.sensors.iter().any(|s| s.topic() == topic) {
            return;
        }
        let json: Value = match serde_json::from_slice(payload) {
            Ok(json) => json,
            Err(err) => {
                eprintln!("Invalid message on {topic}: {err}");
                return;
            }
        };

        let ts = now_ms();
        let mut updates = Vec::new();
        for sensor in &mut self.sensors {
            if sensor.topic() == topic && sensor.update(&json, ts) {
                updates.push(sensor.message());
            }
        }
        self.broadcast(updates);
    }

    fn zigbee(&self) -> Result<&Zigbee, String> {
        match &self.zigbee {
            Some(zigbee) => Ok(zigbee),
            None => Err("Zigbee is disabled".to_string()),
        }
    }
}

impl Hub {
    pub fn new(config: &Config, mqtt: AsyncClient) -> Self {
        let mut sensors = Vec::new();
        for sensor in &config.sensors {
            sensors.push(Sensor::new(sensor.clone(), config.history));
        }

        let zigbee = if config.zigbee.enabled {
            Some(Zigbee::new(&config.zigbee.base_topic))
        } else {
            None
        };

        Self {
            state: Mutex::new(State {
                sensors,
                zigbee,
                system: None,
                subscribers: Vec::new(),
            }),
            mqtt,
        }
    }

    pub fn mqtt(&self) -> &AsyncClient {
        &self.mqtt
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// MQTT topics to subscribe to. In a set, as sensors can share the same one.
    pub fn topics(&self) -> BTreeSet<String> {
        let state = self.state();
        let mut topics = BTreeSet::new();

        for sensor in &state.sensors {
            topics.insert(sensor.topic().to_string());
        }
        if let Some(zigbee) = &state.zigbee {
            topics.insert(zigbee.topic_filter());
        }
        topics
    }

    pub fn handle_mqtt(&self, topic: &str, payload: &[u8], retained: bool) {
        let mut state = self.state();

        // Retained messages are old readings sent back on subscription, they would be recorded
        // with the current time
        if !retained {
            state.update_sensors(topic, payload);
        }

        if let Some(zigbee) = &mut state.zigbee {
            let outcome = zigbee.handle(topic, payload);
            self.apply(&mut state, outcome);
        }
    }

    pub fn mqtt_disconnected(&self) {
        let mut state = self.state();

        // Zigbee2MQTT reports being online again once reconnected
        if let Some(zigbee) = &mut state.zigbee {
            let outcome = zigbee.set_online(false);
            self.apply(&mut state, outcome);
        }
    }

    fn apply(&self, state: &mut State, outcome: Outcome) {
        state.broadcast(outcome.updates);

        if outcome.publish.is_empty() {
            return;
        }
        let mqtt = self.mqtt.clone();
        // Not awaited here: the MQTT loop calling this function is what drains the queue
        tokio::spawn(async move {
            for (topic, payload) in outcome.publish {
                let result = mqtt.publish(topic, QoS::AtMostOnce, false, payload).await;
                if result.is_err() {
                    break;
                }
            }
        });
    }

    pub fn update_system(&self, system: SystemInfo) {
        let mut state = self.state();

        state.broadcast(vec![Message::System(system.clone()).to_line()]);
        state.system = Some(system);
    }

    pub fn check_timeouts(&self) {
        let mut state = self.state();

        let mut updates = Vec::new();
        for sensor in &mut state.sensors {
            if sensor.check_timeout() {
                updates.push(sensor.message());
            }
        }
        state.broadcast(updates);
    }

    pub fn remove(&self, client: &Client) {
        self.state().subscribers.retain(|c| c.id != client.id);
    }

    /// Execute a command, and return the readings if it asked for some.
    pub fn execute(
        &self,
        client: &Client,
        command: Command,
    ) -> Result<Option<Vec<Reading>>, String> {
        let mut state = self.state();

        match command {
            Command::Subscribe => {
                // Done while the state is locked, so that no update is missed or duplicated
                if !state.subscribers.iter().any(|c| c.id == client.id) {
                    state.subscribers.push(client.clone());
                }
                client.send(state.snapshot());
            }
            Command::Set { device, on } => {
                let (topic, payload) = state.zigbee()?.set(&device, on)?;
                self.publish(topic, payload)?;
            }
            Command::PermitJoin { seconds } => {
                let (topic, payload) = state.zigbee()?.permit_join(seconds)?;
                self.publish(topic, payload)?;
            }
            Command::Refresh => {
                let zigbee = state.zigbee()?;
                if !zigbee.is_online() {
                    return Err("Zigbee2MQTT is offline".to_string());
                }
                for (topic, payload) in zigbee.refresh() {
                    self.publish(topic, payload)?;
                }
            }
            Command::History {
                sensor: id,
                since,
                max_points,
            } => {
                let sensor = state.sensors.iter().find(|s| s.id() == id);
                let history = sensor.ok_or("unknown sensor")?.history();
                return Ok(Some(history.get(since, max_points.min(MAX_HISTORY_POINTS))));
            }
        }

        Ok(None)
    }

    fn publish(&self, topic: String, payload: String) -> Result<(), String> {
        self.mqtt
            .try_publish(topic, QoS::AtMostOnce, false, payload)
            .map_err(|_| "too many commands".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rumqttc::{EventLoop, MqttOptions};

    /// The event loop is returned because publishing fails once it is dropped
    fn hub() -> (Hub, EventLoop) {
        let config = Config::parse(include_str!("../hub.example.toml")).unwrap();
        let (mqtt, events) = AsyncClient::new(MqttOptions::new("test", "localhost", 1), 10);

        (Hub::new(&config, mqtt), events)
    }

    fn receive(queue: &mut mpsc::Receiver<String>) -> Vec<Value> {
        let mut messages = Vec::new();
        while let Ok(lines) = queue.try_recv() {
            messages.extend(lines.lines().map(|l| serde_json::from_str(l).unwrap()));
        }
        messages
    }

    #[test]
    fn splits_a_node_payload_into_sensors() {
        let (hub, _events) = hub();
        let (client, mut queue) = Client::new(1);

        hub.execute(&client, Command::Subscribe).unwrap();
        let snapshot = receive(&mut queue);
        assert_eq!(snapshot.first().unwrap()["type"], "hello");
        assert_eq!(snapshot.last().unwrap()["type"], "ready");

        let payload = br#"{"htu_temp":21.5,"htu_hum":48.0}"#;
        hub.handle_mqtt("sensors/room1", payload, true); // retained
        assert!(receive(&mut queue).is_empty());

        hub.handle_mqtt("sensors/room1", payload, false);
        let updates = receive(&mut queue);
        assert_eq!(updates.len(), 1, "the BMP280 has no value");
        assert_eq!(updates[0]["id"], "room1_htu21d");
        assert_eq!(updates[0]["values"]["temperature"], 21.5);
        assert_eq!(updates[0]["online"], true);

        hub.handle_mqtt("sensors/room1", b"not json", false);
        assert!(receive(&mut queue).is_empty());

        let history = Command::History {
            sensor: "room1_htu21d".into(),
            since: 0,
            max_points: 10,
        };
        assert_eq!(hub.execute(&client, history).unwrap().unwrap().len(), 1);
    }

    #[test]
    fn disconnects_slow_clients() {
        let (hub, _events) = hub();
        let (client, _queue) = Client::new(1);
        hub.execute(&client, Command::Subscribe).unwrap();

        for _ in 0..=CLIENT_QUEUE_SIZE {
            hub.update_system(SystemInfo::default());
        }

        assert!(hub.state().subscribers.is_empty());
    }
}
