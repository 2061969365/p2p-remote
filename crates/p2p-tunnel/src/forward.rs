//! Transparent TCP and UDP local port forwarders over a `TunnelSession`.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, watch, Mutex};
use tracing::{debug, warn};

use crate::session::{IncomingStreamEvent, TunnelSession, TunnelTcpStream};

const TCP_COPY_BUF_SIZE: usize = 32 * 1024;
const UDP_MAX_DATAGRAM_SIZE: usize = 65_535;

/// Transport protocol for a port-forwarding rule.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum ForwardProto {
    Tcp,
    Udp,
}

/// A single local-to-remote forwarding rule multiplexed over the tunnel.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForwardRule {
    pub proto: ForwardProto,
    pub listen: String,
    pub target: String,
    pub rule_idx: u16,
}

/// Parse a forwarding rule specification string.
///
/// Supported forms:
/// - `"tcp:47989=127.0.0.1:47989"`
/// - `"udp:47998=127.0.0.1:47998"`
/// - `"tcp:127.0.0.1:47989=127.0.0.1:47989"`
/// - `"tcp:47989=[::1]:47989"`
/// - `"udp:[::1]:47998=[::1]:47998"`
pub fn parse_forward_spec(spec: &str, rule_idx: u16) -> Result<ForwardRule, String> {
    let trimmed = spec.trim();
    let (proto_raw, rest) = trimmed.split_once(':').ok_or_else(|| {
        format!("invalid forward spec '{spec}': expected '<proto>:<listen>=<target>'")
    })?;

    let proto = match proto_raw.trim().to_ascii_lowercase().as_str() {
        "tcp" => ForwardProto::Tcp,
        "udp" => ForwardProto::Udp,
        other => {
            return Err(format!(
                "invalid forward protocol '{other}' in '{spec}': expected 'tcp' or 'udp'"
            ));
        }
    };

    let (listen_raw, target_raw) = rest.split_once('=').ok_or_else(|| {
        format!("invalid forward spec '{spec}': missing '=' between listen and target")
    })?;

    let listen_part = listen_raw.trim();
    let target = target_raw.trim();

    if listen_part.is_empty() {
        return Err(format!(
            "invalid forward spec '{spec}': empty listen address"
        ));
    }
    if target.is_empty() {
        return Err(format!(
            "invalid forward spec '{spec}': empty target address"
        ));
    }

    // Validate target looks like a valid SocketAddr or host:port.
    if target.parse::<SocketAddr>().is_err() {
        let (_, port_str) = target.rsplit_once(':').ok_or_else(|| {
            format!("invalid target address '{target}' in '{spec}': missing port")
        })?;
        port_str
            .parse::<u16>()
            .map_err(|_| format!("invalid target port '{port_str}' in '{spec}'"))?;
    }

    let listen = if let Ok(port) = listen_part.parse::<u16>() {
        if matches!(target.parse::<SocketAddr>(), Ok(SocketAddr::V6(_))) || target.starts_with('[')
        {
            format!("[::1]:{port}")
        } else {
            format!("127.0.0.1:{port}")
        }
    } else if listen_part.parse::<SocketAddr>().is_ok() {
        listen_part.to_string()
    } else {
        let (_, port_str) = listen_part
            .rsplit_once(':')
            .ok_or_else(|| format!("invalid listen address '{listen_part}' in '{spec}'"))?;
        port_str
            .parse::<u16>()
            .map_err(|_| format!("invalid listen port '{port_str}' in '{spec}'"))?;
        listen_part.to_string()
    };

    Ok(ForwardRule {
        proto,
        listen,
        target: target.to_string(),
        rule_idx,
    })
}

async fn pump_tcp_bidirectional(
    local: TcpStream,
    stream: TunnelTcpStream,
    mut shutdown: watch::Receiver<bool>,
) {
    let _ = local.set_nodelay(true);
    let (mut local_read, mut local_write) = local.into_split();
    let (mut tunnel_read, mut tunnel_write) = stream.split();
    let (abort_tx, abort_rx) = watch::channel(false);

    let mut up_shutdown = shutdown.clone();
    let mut up_abort = abort_rx.clone();
    let up = tokio::spawn(async move {
        let mut buf = vec![0u8; TCP_COPY_BUF_SIZE];
        loop {
            if *up_shutdown.borrow() {
                tunnel_write.close().await;
                return Ok::<(), io::Error>(());
            }
            if *up_abort.borrow() {
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "aborted"));
            }
            tokio::select! {
                res = up_shutdown.changed() => {
                    if res.is_err() || *up_shutdown.borrow() {
                        tunnel_write.close().await;
                        return Ok(());
                    }
                }
                res = up_abort.changed() => {
                    if res.is_err() || *up_abort.borrow() {
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "aborted"));
                    }
                }
                read_res = local_read.read(&mut buf) => {
                    match read_res {
                        Ok(0) => {
                            tunnel_write.close().await;
                            return Ok(());
                        }
                        Ok(n) => {
                            if let Err(err) = tunnel_write.send(&buf[..n]).await {
                                debug!(error = %err, "tunnel TCP send failed");
                                return Err(err);
                            }
                        }
                        Err(err) => {
                            debug!(error = %err, "local TCP read failed");
                            tunnel_write.close().await;
                            return Err(err);
                        }
                    }
                }
            }
        }
    });

    let mut down_shutdown = shutdown.clone();
    let mut down_abort = abort_rx;
    let down = tokio::spawn(async move {
        loop {
            if *down_shutdown.borrow() {
                let _ = local_write.shutdown().await;
                return Ok::<(), io::Error>(());
            }
            if *down_abort.borrow() {
                let _ = local_write.shutdown().await;
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "aborted"));
            }
            tokio::select! {
                res = down_shutdown.changed() => {
                    if res.is_err() || *down_shutdown.borrow() {
                        let _ = local_write.shutdown().await;
                        return Ok(());
                    }
                }
                res = down_abort.changed() => {
                    if res.is_err() || *down_abort.borrow() {
                        let _ = local_write.shutdown().await;
                        return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "aborted"));
                    }
                }
                recv_res = tunnel_read.recv() => {
                    match recv_res {
                        Some(data) => {
                            if data.is_empty() {
                                continue;
                            }
                            if let Err(err) = local_write.write_all(&data).await {
                                debug!(error = %err, "local TCP write failed");
                                let _ = local_write.shutdown().await;
                                return Err(err);
                            }
                        }
                        None => {
                            let _ = local_write.shutdown().await;
                            return Ok(());
                        }
                    }
                }
            }
        }
    });

    let mut up = up;
    let mut down = down;
    let mut up_done = false;
    let mut down_done = false;
    loop {
        if up_done && down_done {
            break;
        }
        let shutting_down = *shutdown.borrow();
        if shutting_down {
            if !up_done {
                if tokio::time::timeout(Duration::from_secs(2), &mut up)
                    .await
                    .is_err()
                {
                    up.abort();
                    let _ = (&mut up).await;
                }
                up_done = true;
            }
            if !down_done {
                if tokio::time::timeout(Duration::from_secs(2), &mut down)
                    .await
                    .is_err()
                {
                    down.abort();
                    let _ = (&mut down).await;
                }
                down_done = true;
            }
            break;
        }
        let mut failed = false;
        tokio::select! {
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    continue;
                }
            }
            res = &mut up, if !up_done => {
                up_done = true;
                if !matches!(res, Ok(Ok(()))) {
                    failed = true;
                }
            }
            res = &mut down, if !down_done => {
                down_done = true;
                if !matches!(res, Ok(Ok(()))) {
                    failed = true;
                }
            }
        }
        if failed {
            let _ = abort_tx.send(true);
            break;
        }
    }

    if !up_done {
        up.abort();
        let _ = (&mut up).await;
    }
    if !down_done {
        down.abort();
        let _ = (&mut down).await;
    }
}

fn is_ipv6_target(addr: &str) -> bool {
    matches!(addr.parse::<SocketAddr>(), Ok(SocketAddr::V6(_))) || addr.starts_with('[')
}

/// Run the host-side forwarder until `shutdown` is signaled or `incoming` closes.
///
/// For each incoming TCP stream, connects to the matching local TCP rule target and pumps data
/// bidirectionally. For each incoming UDP datagram, forwards to the matching local UDP rule target
/// via a per-channel socket and relays return datagrams back into the tunnel.
pub async fn run_host_forwarder(
    session: Arc<TunnelSession>,
    mut incoming: mpsc::Receiver<IncomingStreamEvent>,
    rules: Vec<ForwardRule>,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    let mut tcp_rules: HashMap<u16, ForwardRule> = HashMap::new();
    let mut udp_rules: HashMap<u16, ForwardRule> = HashMap::new();
    for rule in rules {
        match rule.proto {
            ForwardProto::Tcp => {
                tcp_rules.insert(rule.rule_idx, rule);
            }
            ForwardProto::Udp => {
                udp_rules.insert(rule.rule_idx, rule);
            }
        }
    }

    let mut udp_sockets: HashMap<u16, Arc<UdpSocket>> = HashMap::new();

    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            maybe_event = incoming.recv() => {
                let Some(event) = maybe_event else {
                    break;
                };
                match event {
                    IncomingStreamEvent::TcpOpen { stream_id, rule_idx, mut stream } => {
                        let Some(rule) = tcp_rules.get(&rule_idx).cloned() else {
                            warn!(stream_id, rule_idx, "host forwarder received TcpOpen for unknown rule");
                            stream.close().await;
                            continue;
                        };
                        let task_shutdown = shutdown.clone();
                        tokio::spawn(async move {
                            match TcpStream::connect(&rule.target).await {
                                Ok(local) => {
                                    pump_tcp_bidirectional(local, stream, task_shutdown).await;
                                }
                                Err(err) => {
                                    warn!(
                                        stream_id,
                                        rule_idx = rule.rule_idx,
                                        target = %rule.target,
                                        error = %err,
                                        "host forwarder failed to connect to TCP target"
                                    );
                                    stream.close().await;
                                }
                            }
                        });
                    }
                    IncomingStreamEvent::UdpData { channel_id, data } => {
                        let Some(rule) = udp_rules.get(&channel_id).cloned() else {
                            warn!(channel_id, "host forwarder received UdpData for unknown rule");
                            continue;
                        };
                        let socket = if let Some(existing) = udp_sockets.get(&channel_id) {
                            existing.clone()
                        } else {
                            let bind_addr = if is_ipv6_target(&rule.target) {
                                "[::]:0"
                            } else {
                                "0.0.0.0:0"
                            };
                            let sock = match UdpSocket::bind(bind_addr).await {
                                Ok(s) => Arc::new(s),
                                Err(err) => {
                                    warn!(
                                        channel_id,
                                        bind_addr,
                                        error = %err,
                                        "host forwarder failed to bind local UDP socket"
                                    );
                                    continue;
                                }
                            };
                            let reader_sock = sock.clone();
                            let reader_session = session.clone();
                            let mut reader_shutdown = shutdown.clone();
                            tokio::spawn(async move {
                                let mut buf = vec![0u8; UDP_MAX_DATAGRAM_SIZE];
                                loop {
                                    tokio::select! {
                                        res = reader_shutdown.changed() => {
                                            if res.is_err() || *reader_shutdown.borrow() {
                                                break;
                                            }
                                        }
                                        recv_res = reader_sock.recv_from(&mut buf) => {
                                            match recv_res {
                                                Ok((n, _src)) => {
                                                    if let Err(err) = reader_session.send_udp(channel_id, &buf[..n]).await {
                                                        debug!(channel_id, error = %err, "host UDP relay send failed");
                                                        break;
                                                    }
                                                }
                                                Err(err) => {
                                                    if matches!(
                                                        err.kind(),
                                                        io::ErrorKind::ConnectionReset
                                                            | io::ErrorKind::ConnectionAborted
                                                            | io::ErrorKind::WouldBlock
                                                            | io::ErrorKind::Interrupted
                                                    ) {
                                                        debug!(channel_id, error = %err, "host local UDP recv transient error");
                                                        continue;
                                                    }
                                                    debug!(channel_id, error = %err, "host local UDP recv failed");
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            });
                            udp_sockets.insert(channel_id, sock.clone());
                            sock
                        };

                        if let Err(err) = socket.send_to(&data, &rule.target).await {
                            warn!(
                                channel_id,
                                target = %rule.target,
                                error = %err,
                                "host forwarder failed to send UDP datagram to target"
                            );
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

/// Bind guest-side local TCP listeners and UDP sockets for all `rules`, spawn their forwarding
/// loops, and return the bound local addresses in the same order as `rules`.
pub async fn run_guest_forwarder(
    session: Arc<TunnelSession>,
    mut incoming: mpsc::Receiver<IncomingStreamEvent>,
    rules: Vec<ForwardRule>,
    shutdown: watch::Receiver<bool>,
) -> io::Result<Vec<SocketAddr>> {
    let mut bound_addrs = Vec::with_capacity(rules.len());
    let mut udp_sockets: HashMap<u16, Arc<UdpSocket>> = HashMap::new();
    let last_clients: Arc<Mutex<HashMap<u16, SocketAddr>>> = Arc::new(Mutex::new(HashMap::new()));

    for rule in rules {
        match rule.proto {
            ForwardProto::Tcp => {
                let listener = TcpListener::bind(&rule.listen).await?;
                bound_addrs.push(listener.local_addr()?);

                let accept_session = session.clone();
                let mut accept_shutdown = shutdown.clone();
                let rule_idx = rule.rule_idx;

                tokio::spawn(async move {
                    loop {
                        if *accept_shutdown.borrow() {
                            break;
                        }
                        tokio::select! {
                            res = accept_shutdown.changed() => {
                                if res.is_err() || *accept_shutdown.borrow() {
                                    break;
                                }
                            }
                            accept_res = listener.accept() => {
                                match accept_res {
                                    Ok((local, _peer)) => {
                                        let conn_session = accept_session.clone();
                                        let conn_shutdown = accept_shutdown.clone();
                                        tokio::spawn(async move {
                                            match conn_session.open_tcp(rule_idx).await {
                                                Ok(stream) => {
                                                    pump_tcp_bidirectional(local, stream, conn_shutdown).await;
                                                }
                                                Err(err) => {
                                                    warn!(
                                                        rule_idx,
                                                        error = %err,
                                                        "guest forwarder failed to open tunnel TCP stream"
                                                    );
                                                }
                                            }
                                        });
                                    }
                                    Err(err) => {
                                        warn!(rule_idx, error = %err, "guest TCP accept failed");
                                        break;
                                    }
                                }
                            }
                        }
                    }
                });
            }
            ForwardProto::Udp => {
                let socket = Arc::new(UdpSocket::bind(&rule.listen).await?);
                bound_addrs.push(socket.local_addr()?);
                udp_sockets.insert(rule.rule_idx, socket.clone());

                let reader_sock = socket.clone();
                let reader_session = session.clone();
                let reader_clients = last_clients.clone();
                let mut reader_shutdown = shutdown.clone();
                let channel_id = rule.rule_idx;

                tokio::spawn(async move {
                    let mut buf = vec![0u8; UDP_MAX_DATAGRAM_SIZE];
                    loop {
                        if *reader_shutdown.borrow() {
                            break;
                        }
                        tokio::select! {
                            res = reader_shutdown.changed() => {
                                if res.is_err() || *reader_shutdown.borrow() {
                                    break;
                                }
                            }
                            recv_res = reader_sock.recv_from(&mut buf) => {
                                match recv_res {
                                    Ok((n, src)) => {
                                        reader_clients.lock().await.insert(channel_id, src);
                                        if let Err(err) = reader_session.send_udp(channel_id, &buf[..n]).await {
                                            debug!(channel_id, error = %err, "guest UDP tunnel send failed");
                                            break;
                                        }
                                    }
                                    Err(err) => {
                                        if matches!(
                                            err.kind(),
                                            io::ErrorKind::ConnectionReset
                                                | io::ErrorKind::ConnectionAborted
                                                | io::ErrorKind::WouldBlock
                                                | io::ErrorKind::Interrupted
                                        ) {
                                            debug!(channel_id, error = %err, "guest local UDP recv transient error");
                                            continue;
                                        }
                                        debug!(channel_id, error = %err, "guest local UDP recv failed");
                                        break;
                                    }
                                }
                            }
                        }
                    }
                });
            }
        }
    }

    let mut dispatch_shutdown = shutdown.clone();
    tokio::spawn(async move {
        loop {
            if *dispatch_shutdown.borrow() {
                break;
            }
            tokio::select! {
                res = dispatch_shutdown.changed() => {
                    if res.is_err() || *dispatch_shutdown.borrow() {
                        break;
                    }
                }
                maybe_event = incoming.recv() => {
                    let Some(event) = maybe_event else {
                        break;
                    };
                    match event {
                        IncomingStreamEvent::UdpData { channel_id, data } => {
                            let Some(sock) = udp_sockets.get(&channel_id) else {
                                warn!(channel_id, "guest forwarder received UdpData for unknown channel");
                                continue;
                            };
                            let client_addr = {
                                let guard = last_clients.lock().await;
                                guard.get(&channel_id).copied()
                            };
                            if let Some(dst) = client_addr {
                                if let Err(err) = sock.send_to(&data, dst).await {
                                    debug!(channel_id, dst = %dst, error = %err, "guest local UDP send_to failed");
                                }
                            }
                        }
                        IncomingStreamEvent::TcpOpen { stream_id, rule_idx, mut stream } => {
                            debug!(stream_id, rule_idx, "guest forwarder ignoring unexpected incoming TcpOpen");
                            stream.close().await;
                        }
                    }
                }
            }
        }
    });

    Ok(bound_addrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_tcp_and_udp_bare_ports() {
        let tcp = parse_forward_spec("tcp:47989=127.0.0.1:47989", 0).unwrap();
        assert_eq!(tcp.proto, ForwardProto::Tcp);
        assert_eq!(tcp.listen, "127.0.0.1:47989");
        assert_eq!(tcp.target, "127.0.0.1:47989");
        assert_eq!(tcp.rule_idx, 0);

        let udp = parse_forward_spec("udp:47998=127.0.0.1:47998", 3).unwrap();
        assert_eq!(udp.proto, ForwardProto::Udp);
        assert_eq!(udp.listen, "127.0.0.1:47998");
        assert_eq!(udp.target, "127.0.0.1:47998");
        assert_eq!(udp.rule_idx, 3);
    }

    #[test]
    fn parse_ipv6_and_explicit_listen() {
        let v6 = parse_forward_spec("tcp:47989=[::1]:47989", 1).unwrap();
        assert_eq!(v6.listen, "[::1]:47989");
        assert_eq!(v6.target, "[::1]:47989");

        let explicit = parse_forward_spec("UDP:0.0.0.0:0=[::1]:47998", 2).unwrap();
        assert_eq!(explicit.proto, ForwardProto::Udp);
        assert_eq!(explicit.listen, "0.0.0.0:0");
        assert_eq!(explicit.target, "[::1]:47998");
    }

    #[test]
    fn parse_invalid_specs_rejected() {
        assert!(parse_forward_spec("sctp:1234=127.0.0.1:1234", 0).is_err());
        assert!(parse_forward_spec("tcp:1234", 0).is_err());
        assert!(parse_forward_spec("tcp:=127.0.0.1:1234", 0).is_err());
        assert!(parse_forward_spec("tcp:1234=", 0).is_err());
        assert!(parse_forward_spec("tcp:1234=127.0.0.1:notaport", 0).is_err());
    }
}
