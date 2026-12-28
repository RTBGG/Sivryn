use std::time::Duration;

use futures::{SinkExt, StreamExt};
use sivryn_protocol::DeviceId;
use sivryn_protocol::gateway::{ClientMessage, ServerMessage};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::{ApiClient, ClientError};

/// A live gateway connection. Server messages arrive on `events`; dropping
/// the receiver closes the connection.
pub struct GatewayConnection {
    pub events: mpsc::Receiver<ServerMessage>,
}

/// rustls needs a process-wide crypto provider for `wss://` (gateway and
/// LiveKit). Clients pull in both `ring` and `aws-lc-rs` through their
/// dependencies, and with two candidates rustls refuses to pick one and
/// panics. Call this at startup; an already installed provider is kept.
pub fn install_crypto_provider() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// Connects, identifies and keeps the connection alive with heartbeats in a
/// background task. Reconnecting after a drop is up to the caller.
pub async fn connect_gateway(api: &ApiClient, device_id: Option<DeviceId>) -> Result<GatewayConnection, ClientError> {
    install_crypto_provider();
    let token = api.token().ok_or(ClientError::NotLoggedIn)?.to_owned();
    let (socket, _) =
        tokio::time::timeout(Duration::from_secs(12), tokio_tungstenite::connect_async(api.gateway_url()))
            .await
            .map_err(|_| ClientError::Api {
                status: reqwest::StatusCode::GATEWAY_TIMEOUT,
                code: "timeout".into(),
                message: "gateway handshake timed out".into(),
            })?
            .map_err(|e| ClientError::InvalidUrl(format!("gateway: {e}")))?;
    let (mut sink, mut stream) = socket.split();
    let (tx, events) = mpsc::channel(256);

    tokio::spawn(async move {
        let send = |msg: &ClientMessage| {
            WsMessage::Text(serde_json::to_string(msg).expect("client messages serialize").into())
        };

        let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
        let mut seq = 0u64;
        let mut ack = 0u64;
        let write_timeout = Duration::from_secs(10);
        if !matches!(
            tokio::time::timeout(write_timeout, sink.send(send(&ClientMessage::Identify { token, device_id }))).await,
            Ok(Ok(()))
        ) {
            return;
        }

        let identify_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut ready = false;
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                _ = tokio::time::sleep_until(identify_deadline), if !ready => {
                    tracing::warn!("gateway identification timed out");
                    break;
                }
                frame = stream.next() => {
                    let Some(Ok(frame)) = frame else { break };
                    let WsMessage::Text(text) = frame else { continue };
                    let msg = match serde_json::from_str::<ServerMessage>(text.as_str()) {
                        Ok(msg) => msg,
                        Err(e) => {
                            tracing::warn!(error = %e, "ignoring unknown gateway message");
                            continue;
                        }
                    };
                    if matches!(msg, ServerMessage::Ready { .. }) {
                        ready = true;
                    }
                    if let ServerMessage::Hello { heartbeat_interval_ms, .. } = &msg {
                        heartbeat = tokio::time::interval(Duration::from_millis((*heartbeat_interval_ms).clamp(500, 15_000)));
                        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    }
                    if let ServerMessage::HeartbeatAck { seq: received } = &msg
                        && *received <= seq {
                        ack = ack.max(*received);
                    }
                    if tx.send(msg).await.is_err() {
                        break;
                    }
                }
                _ = heartbeat.tick() => {
                    if seq - ack >= 2 {
                        tracing::warn!("gateway heartbeats unanswered, reconnecting");
                        break;
                    }
                    seq += 1;
                    if !matches!(tokio::time::timeout(write_timeout, sink.send(send(&ClientMessage::Heartbeat { seq }))).await, Ok(Ok(()))) {
                        break;
                    }
                }
            }
        }
        drop(tx);
        let _ = tokio::time::timeout(Duration::from_secs(2), sink.close()).await;
    });

    Ok(GatewayConnection { events })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    #[tokio::test]
    async fn a_silent_socket_closes_and_the_next_connection_stays_usable() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api =
            ApiClient::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap().with_token("test".into());
        let peer = tokio::spawn(async move {
            for respond in [false, true] {
                let mut ws = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0).await.unwrap();
                let hello = ServerMessage::Hello { heartbeat_interval_ms: 500, version: 1 };
                ws.send(WsMessage::Text(serde_json::to_string(&hello).unwrap().into())).await.unwrap();
                while let Some(Ok(WsMessage::Text(frame))) = ws.next().await {
                    if respond && let ClientMessage::Heartbeat { seq } = serde_json::from_str(&frame).unwrap() {
                        let reply = ServerMessage::HeartbeatAck { seq };
                        ws.send(WsMessage::Text(serde_json::to_string(&reply).unwrap().into())).await.unwrap();
                    }
                }
            }
        });
        timeout(Duration::from_secs(8), async {
            let mut first = connect_gateway(&api, None).await.unwrap();
            assert!(matches!(first.events.recv().await, Some(ServerMessage::Hello { .. })));
            assert!(first.events.recv().await.is_none());
            let mut second = connect_gateway(&api, None).await.unwrap();
            assert!(matches!(second.events.recv().await, Some(ServerMessage::Hello { .. })));
            for _ in 0..4 {
                assert!(matches!(second.events.recv().await, Some(ServerMessage::HeartbeatAck { .. })));
            }
            drop(second);
            peer.await.unwrap();
        })
        .await
        .unwrap();
    }
}
