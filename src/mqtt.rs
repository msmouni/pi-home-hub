use crate::{config::MqttConfig, hub::Hub};
use rumqttc::{AsyncClient, Event, EventLoop, MqttOptions, Packet, QoS};
use std::{sync::Arc, time::Duration};

const RETRY_DELAY: Duration = Duration::from_secs(2);
const MAX_PACKET_SIZE: usize = 1024 * 1024; // the Zigbee2MQTT device list is large
const QUEUE_SIZE: usize = 100;

pub fn connect(config: &MqttConfig) -> (AsyncClient, EventLoop) {
    let mut options = MqttOptions::new(&config.client_id, &config.host, config.port);

    options.set_keep_alive(Duration::from_secs(5));
    options.set_max_packet_size(MAX_PACKET_SIZE, MAX_PACKET_SIZE);
    if let (Some(username), Some(password)) = (&config.username, &config.password) {
        options.set_credentials(username, password);
    }

    AsyncClient::new(options, QUEUE_SIZE)
}

pub async fn run(mut events: EventLoop, hub: Arc<Hub>) {
    let mut failing = false; // to log errors once

    loop {
        match events.poll().await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                println!("MQTT connected");
                failing = false;

                // On every connection, as the broker forgets subscriptions
                subscribe(hub.clone());
            }
            Ok(Event::Incoming(Packet::Publish(p))) => {
                hub.handle_mqtt(&p.topic, &p.payload, p.retain);
            }
            Ok(_) => {}
            Err(err) => {
                if !failing {
                    eprintln!("MQTT error: {err}");
                    failing = true;
                }
                hub.mqtt_disconnected();
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }
    }
}

/// Done in another task: the MQTT loop can't wait here, as it is what drains the queue.
fn subscribe(hub: Arc<Hub>) {
    tokio::spawn(async move {
        for topic in hub.topics() {
            if let Err(err) = hub.mqtt().subscribe(topic, QoS::AtMostOnce).await {
                eprintln!("MQTT subscribe error: {err}");
            }
        }
    });
}
