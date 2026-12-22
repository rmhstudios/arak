//! WebSocket transport to Steam connection managers (CMs).

use base64::Engine as _;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::{Error, net, packet};

/// Something that can carry a TLS session (plain TCP, or TCP tunnelled through a proxy).
trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// Bidirectional frame channels for an open CM connection.
pub struct Connection {
    pub outgoing: mpsc::UnboundedSender<Bytes>,
    pub incoming: mpsc::UnboundedReceiver<Result<Bytes, Error>>,
}

async fn tcp_connect(host: &str, port: u16) -> Result<TcpStream, Error> {
    let Some(proxy) = net::proxy_for(host) else {
        let stream = TcpStream::connect((host, port)).await?;
        stream.set_nodelay(true)?;
        return Ok(stream);
    };

    let proxy_host = proxy
        .host_str()
        .ok_or_else(|| Error::Protocol("invalid proxy URL".into()))?;
    let proxy_port = proxy.port_or_known_default().unwrap_or(8080);
    let mut stream = TcpStream::connect((proxy_host, proxy_port)).await?;
    stream.set_nodelay(true)?;

    let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if !proxy.username().is_empty() {
        let creds = format!("{}:{}", proxy.username(), proxy.password().unwrap_or(""));
        let encoded = base64::engine::general_purpose::STANDARD.encode(creds);
        request.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;

    // Read the proxy's response headers byte-by-byte so no tunnel data is consumed.
    let mut response = Vec::with_capacity(256);
    while !response.ends_with(b"\r\n\r\n") {
        if response.len() > 16 * 1024 {
            return Err(Error::Protocol("proxy response too large".into()));
        }
        response.push(stream.read_u8().await?);
    }
    let status_line = String::from_utf8_lossy(&response);
    let ok = status_line
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .is_some_and(|code| code == "200");
    if !ok {
        return Err(Error::Protocol(format!(
            "proxy refused CONNECT: {}",
            status_line.lines().next().unwrap_or_default()
        )));
    }
    Ok(stream)
}

/// Opens `wss://{endpoint}/cmsocket/` and spawns reader/writer tasks.
pub async fn connect(endpoint: &str) -> Result<Connection, Error> {
    let (host, port) = match endpoint.rsplit_once(':') {
        Some((h, p)) => (
            h.to_owned(),
            p.parse::<u16>()
                .map_err(|_| Error::Protocol("bad CM port".into()))?,
        ),
        None => (endpoint.to_owned(), 443),
    };
    let tcp = tcp_connect(&host, port).await?;

    let connector = tokio_rustls::TlsConnector::from(net::websocket_tls()?);
    let server_name = rustls::pki_types::ServerName::try_from(host.clone())
        .map_err(|_| Error::Protocol("invalid CM host name".into()))?;
    let tls = connector.connect(server_name, tcp).await?;
    let io: Box<dyn Io> = Box::new(tls);

    let url = format!("wss://{host}:{port}/cmsocket/");
    let config = WebSocketConfig::default()
        .max_message_size(Some(packet::MAX_FRAME))
        .max_frame_size(Some(packet::MAX_FRAME));
    let (ws, _resp) = tokio_tungstenite::client_async_with_config(url, io, Some(config)).await?;
    let (mut sink, mut stream) = ws.split();

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Bytes>();
    let (in_tx, in_rx) = mpsc::unbounded_channel();

    let writer_in_tx = in_tx.clone();
    tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if let Err(e) = sink.send(WsMessage::Binary(frame)).await {
                let _ = writer_in_tx.send(Err(e.into()));
                break;
            }
        }
        let _ = sink.close().await;
    });

    tokio::spawn(async move {
        while let Some(msg) = stream.next().await {
            let item = match msg {
                Ok(WsMessage::Binary(b)) => Ok(b),
                Ok(WsMessage::Close(_)) => break,
                Ok(_) => continue,
                Err(e) => Err(e.into()),
            };
            let stop = item.is_err();
            if in_tx.send(item).is_err() || stop {
                break;
            }
        }
    });

    Ok(Connection {
        outgoing: out_tx,
        incoming: in_rx,
    })
}
