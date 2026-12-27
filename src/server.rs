use crate::{
    hub::{Client, Hub},
    protocol::{Message, Request},
};
use futures_util::StreamExt;
use serde_json::Value;
use std::{fs, io, os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::{unix::OwnedReadHalf, unix::OwnedWriteHalf, UnixListener, UnixStream},
    sync::mpsc,
    time::timeout,
};
use tokio_util::codec::{FramedRead, LinesCodec};

const MAX_REQUEST_LENGTH: usize = 4096;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Devices can be controlled from the socket, so it is not open to everyone
const SOCKET_MODE: u32 = 0o660;

pub async fn listen(path: &Path) -> io::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }

    // Replace the socket of a previous run, but not the one of a running hub
    if path.exists() {
        if UnixStream::connect(path).await.is_ok() {
            return Err(io::ErrorKind::AddrInUse.into());
        }
        fs::remove_file(path)?;
    }

    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(SOCKET_MODE))?;

    Ok(listener)
}

pub async fn run(listener: UnixListener, hub: Arc<Hub>) {
    let mut client_id = 0;

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                client_id += 1;
                tokio::spawn(handle_client(client_id, stream, hub.clone()));
            }
            Err(err) => {
                eprintln!("Failed to accept a client: {err}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn handle_client(id: u64, stream: UnixStream, hub: Arc<Hub>) {
    let (client, queue) = Client::new(id);
    let (reader, writer) = stream.into_split();
    let writing = tokio::spawn(write_messages(writer, queue));

    tokio::select! {
        // The client may only have stopped sending: the writing task still sends it what is in
        // the queue, then ends as the queue is closed when the client is dropped below
        _ = read_requests(reader, &client, &hub) => {}
        _ = client.kicked.notified() => {
            eprintln!("Client too slow, disconnected");
            writing.abort();
        }
    }

    hub.remove(&client);
}

async fn read_requests(reader: OwnedReadHalf, client: &Client, hub: &Hub) {
    let codec = LinesCodec::new_with_max_length(MAX_REQUEST_LENGTH);
    let mut lines = FramedRead::new(reader, codec);

    while let Some(Ok(line)) = lines.next().await {
        let (req, result) = match serde_json::from_str::<Request>(&line) {
            Ok(request) => (request.req, hub.execute(client, request.command)),
            Err(err) => (
                request_number(&line),
                Err(format!("invalid request: {err}")),
            ),
        };
        let (error, readings) = match result {
            Ok(readings) => (None, readings),
            Err(err) => (Some(err), None),
        };

        // Without a request number, only errors are reported
        if req.is_some() || error.is_some() {
            let message = Message::Result {
                req,
                ok: error.is_none(),
                error,
                readings,
            };
            client.send(message.to_line());
        }
    }
}

/// Number of a request that is otherwise invalid, so that the client knows which one failed.
fn request_number(line: &str) -> Option<u64> {
    let json: Value = serde_json::from_str(line).ok()?;
    json["req"].as_u64()
}

async fn write_messages(mut writer: OwnedWriteHalf, mut queue: mpsc::Receiver<String>) {
    while let Some(mut line) = queue.recv().await {
        line.push('\n');

        match timeout(WRITE_TIMEOUT, writer.write_all(line.as_bytes())).await {
            Ok(Ok(())) => {}
            _ => return, // too slow, or gone
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use rumqttc::{AsyncClient, MqttOptions};
    use serde_json::json;
    use tokio::io::AsyncReadExt;

    /// Send requests, stop sending, and return everything received until the disconnection.
    async fn exchange(requests: &str) -> Vec<Value> {
        let config = Config::parse(include_str!("../hub.example.toml")).unwrap();
        let (mqtt, _events) = AsyncClient::new(MqttOptions::new("test", "localhost", 1), 10);
        let (mut stream, server) = UnixStream::pair().unwrap();

        stream.write_all(requests.as_bytes()).await.unwrap();
        stream.shutdown().await.unwrap();
        handle_client(1, server, Arc::new(Hub::new(&config, mqtt))).await;

        let mut received = String::new();
        stream.read_to_string(&mut received).await.unwrap();
        received
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn replies_after_the_client_stops_sending() {
        let received = exchange(
            "{\"cmd\":\"subscribe\"}\n{\"req\":1,\"cmd\":\"history\",\"sensor\":\"room1_htu21d\"}\n",
        )
        .await;

        assert_eq!(received.first().unwrap()["type"], "hello");
        assert_eq!(
            received.last().unwrap(),
            &json!({"type": "result", "req": 1, "ok": true, "readings": []})
        );
    }

    #[tokio::test]
    async fn invalid_requests_keep_their_number() {
        let received = exchange("{\"req\":7,\"cmd\":\"bogus\"}\nnot json\n").await;

        assert_eq!(received.len(), 2);
        assert_eq!(received[0]["req"], 7);
        assert_eq!(received[0]["ok"], false);
        assert_eq!(received[1]["req"], Value::Null);
    }
}
