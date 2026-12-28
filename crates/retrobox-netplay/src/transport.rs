//! 局域网联机传输层：
//! 1. 可注入假时钟、控制/输入分流乱序与丢包的纯内存传输（`MemoryNetwork`），用于状态机与异常确定性测试；
//! 2. 基于 `quinn 0.11` + `rustls 0.23`（`ring` TLS 1.3 + SHA-256 证书指纹锁定 + 禁用 0-RTT + Control/Input 多流分离 + TLS Exporter SAS）的真实局域网 QUIC 传输。

use crate::invite::{is_allowed_lan_ip, RoomIdentity};
use crate::protocol::{
    read_framed, write_framed, NetMessage, ProtocolError, StreamKind, WireHeader,
};
use crate::session::{GuestSession, HostSession, SessionAction, SessionEvent};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use retrobox_domain::netplay::sha256_bytes;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::mpsc;

pub const NETPLAY_ALPN: &[u8] = b"retrobox-netplay/1";
const STREAM_TAG_CONTROL: u8 = 0x01;
const STREAM_TAG_INPUT: u8 = 0x02;

/// 跨线程可控的轻量单线程异步运行时（供 `QuicLanHost` / `QuicLanGuest` 保持 UDP reactor 与读写泵存活）。
pub struct NetplayAsyncRuntime {
    handle: tokio::runtime::Handle,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl NetplayAsyncRuntime {
    pub fn start(name: &str) -> Result<Self, TransportError> {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<
            Result<(tokio::runtime::Handle, tokio::sync::oneshot::Sender<()>), String>,
        >(1);
        let thread_name = format!("retrobox-{name}");
        let thread = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                crate::prioritize_lan_thread();
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
                let handle = rt.handle().clone();
                if ready_tx.send(Ok((handle, stop_tx))).is_err() {
                    return;
                }
                rt.block_on(async move {
                    let _ = stop_rx.await;
                });
            })
            .map_err(|e| TransportError::Io(e.to_string()))?;

        let (handle, shutdown_tx) = ready_rx
            .recv()
            .map_err(|_| TransportError::Io("netplay runtime init aborted".into()))?
            .map_err(TransportError::Io)?;
        Ok(Self {
            handle,
            shutdown_tx: Some(shutdown_tx),
            thread: Some(thread),
        })
    }

    pub fn spawn<F>(&self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.handle.spawn(fut);
    }

    /// 在本运行时的专属 reactor 上执行未来任务并等待返回（确保 QUIC socket 绑定在存活中的 reactor）。
    pub fn run_blocking<F>(&self, fut: F) -> F::Output
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.handle.spawn(async move {
            let res = fut.await;
            let _ = tx.send(res);
        });
        rx.recv().expect("netplay async task terminated prematurely")
    }
}

impl Drop for NetplayAsyncRuntime {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// 在当前线程创建并运行单线程隔离网络运行时（符合每会话独立小线程预算且不阻塞 UI 线程）。
pub fn block_on_local<F: std::future::Future>(fut: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build netplay local tokio runtime")
        .block_on(fut)
}

/// 异步休眠辅助，避免上层测试或适配器直接依赖 `tokio`。
pub async fn sleep_ms(ms: u64) {
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
}

/// 带超时接收远端下一条协议帧。
pub async fn recv_timeout(
    chan: &QuicPeerChannel,
    ms: u64,
) -> Option<(StreamKind, WireHeader, NetMessage)> {
    tokio::time::timeout(std::time::Duration::from_millis(ms), chan.recv())
        .await
        .ok()
        .flatten()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    DisallowedAddress(SocketAddr),
    HandshakeFailed(String),
    CertificateMismatch,
    Protocol(ProtocolError),
    QueueFull,
    Closed,
    Io(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DisallowedAddress(addr) => {
                write!(f, "disallowed non-LAN address port {}", addr.port())
            }
            Self::HandshakeFailed(e) => write!(f, "QUIC handshake failed: {e}"),
            Self::CertificateMismatch => {
                write!(f, "remote host certificate fingerprint mismatch")
            }
            Self::Protocol(p) => write!(f, "{p}"),
            Self::QueueFull => write!(f, "QUIC send queue full"),
            Self::Closed => write!(f, "QUIC connection closed"),
            Self::Io(e) => write!(f, "transport io error: {e}"),
        }
    }
}

impl std::error::Error for TransportError {}

impl From<ProtocolError> for TransportError {
    fn from(value: ProtocolError) -> Self {
        Self::Protocol(value)
    }
}

// ---------------------------------------------------------------------------
// 确定性多流内存网络模拟（用于无网卡离线测试：支持跨流乱序、单向延迟、断开）
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct QueuedPacket {
    deliver_at_ms: u64,
    seq_order: u64,
    from_host: bool,
    conn_id: u64,
    stream: StreamKind,
    header: WireHeader,
    msg: NetMessage,
}

#[derive(Default, Debug)]
pub struct MemoryNetwork {
    pub now_ms: u64,
    pub host_to_guest_control_ms: u64,
    pub host_to_guest_input_ms: u64,
    pub guest_to_host_control_ms: u64,
    pub guest_to_host_input_ms: u64,
    pub hold_control_deliveries: bool,
    pub hold_input_deliveries: bool,
    seq_gen: u64,
    queue: VecDeque<QueuedPacket>,
    pub host_events: Vec<SessionEvent>,
    pub guest_events: BTreeMap<u64, Vec<SessionEvent>>,
    pub closed_conns: BTreeMap<u64, bool>,
}

impl MemoryNetwork {
    pub fn new(now_ms: u64) -> Self {
        Self {
            now_ms,
            ..Default::default()
        }
    }

    pub fn connect_guest(
        &mut self,
        host: &mut HostSession,
        guest: &mut GuestSession,
        tls_exporter_32: [u8; 32],
    ) {
        let cid = guest.conn_id;
        let ha = host.on_connect(cid, tls_exporter_32, self.now_ms);
        self.enqueue_host_actions(ha);
        let ga = guest.on_tls_connected(tls_exporter_32, self.now_ms);
        self.enqueue_guest_actions(cid, ga);
    }

    pub fn enqueue_host_actions(&mut self, actions: Vec<SessionAction>) {
        for act in actions {
            match act {
                SessionAction::Send {
                    conn_id,
                    stream,
                    header,
                    msg,
                } => {
                    if self.closed_conns.get(&conn_id).copied().unwrap_or(false) {
                        continue;
                    }
                    let delay = match stream {
                        StreamKind::Control => self.host_to_guest_control_ms,
                        StreamKind::Input => self.host_to_guest_input_ms,
                    };
                    self.seq_gen += 1;
                    self.queue.push_back(QueuedPacket {
                        deliver_at_ms: self.now_ms + delay,
                        seq_order: self.seq_gen,
                        from_host: true,
                        conn_id,
                        stream,
                        header,
                        msg,
                    });
                }
                SessionAction::Close { conn_id, .. } => {
                    self.closed_conns.insert(conn_id, true);
                }
                SessionAction::Event(ev) => self.host_events.push(ev),
            }
        }
    }

    pub fn enqueue_guest_actions(&mut self, conn_id: u64, actions: Vec<SessionAction>) {
        for act in actions {
            match act {
                SessionAction::Send {
                    conn_id: cid,
                    stream,
                    header,
                    msg,
                } => {
                    if self.closed_conns.get(&cid).copied().unwrap_or(false) {
                        continue;
                    }
                    let delay = match stream {
                        StreamKind::Control => self.guest_to_host_control_ms,
                        StreamKind::Input => self.guest_to_host_input_ms,
                    };
                    self.seq_gen += 1;
                    self.queue.push_back(QueuedPacket {
                        deliver_at_ms: self.now_ms + delay,
                        seq_order: self.seq_gen,
                        from_host: false,
                        conn_id: cid,
                        stream,
                        header,
                        msg,
                    });
                }
                SessionAction::Close { conn_id: cid, .. } => {
                    self.closed_conns.insert(cid, true);
                }
                SessionAction::Event(ev) => {
                    self.guest_events.entry(conn_id).or_default().push(ev);
                }
            }
        }
    }

    pub fn pump(&mut self, host: &mut HostSession, guests: &mut [&mut GuestSession]) -> usize {
        let mut delivered = 0usize;
        loop {
            let mut next_idx: Option<usize> = None;
            let mut best_key: Option<(u64, u64)> = None;
            for (idx, pkt) in self.queue.iter().enumerate() {
                if pkt.deliver_at_ms > self.now_ms {
                    continue;
                }
                if self.hold_control_deliveries && pkt.stream == StreamKind::Control {
                    continue;
                }
                if self.hold_input_deliveries && pkt.stream == StreamKind::Input {
                    continue;
                }
                let key = (pkt.deliver_at_ms, pkt.seq_order);
                if best_key.is_none_or(|b| key < b) {
                    best_key = Some(key);
                    next_idx = Some(idx);
                }
            }
            let Some(idx) = next_idx else {
                break;
            };
            let pkt = self.queue.remove(idx).unwrap();
            delivered += 1;
            if pkt.from_host {
                if let Some(g) = guests.iter_mut().find(|g| g.conn_id == pkt.conn_id) {
                    let ga = g.on_message(pkt.header, pkt.msg, self.now_ms);
                    self.enqueue_guest_actions(pkt.conn_id, ga);
                }
            } else {
                let ha = host.on_message(pkt.conn_id, pkt.header, pkt.msg, self.now_ms);
                self.enqueue_host_actions(ha);
            }
        }
        delivered
    }

    pub fn advance_and_pump(
        &mut self,
        delta_ms: u64,
        host: &mut HostSession,
        guests: &mut [&mut GuestSession],
    ) {
        self.now_ms += delta_ms;
        self.pump(host, guests);
        let ht = host.tick(self.now_ms);
        self.enqueue_host_actions(ht);
        for g in guests.iter_mut() {
            let cid = g.conn_id;
            let gt = g.tick(self.now_ms);
            self.enqueue_guest_actions(cid, gt);
        }
        self.pump(host, guests);
    }

    pub fn queued_len(&self) -> usize {
        self.queue.len()
    }
}

// ---------------------------------------------------------------------------
// QUIC / rustls 真实传输实现（TLS 1.3 + 指纹锁定 + 禁用 0-RTT + 多流分离）
// ---------------------------------------------------------------------------

#[allow(deprecated)]
fn ring_crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    // 局域网首期仅用证书指纹锁定 + Ed25519 TLS 1.3，无需联网下载新后量子依赖。
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug)]
struct PinnedHostCertVerifier {
    expected_sha256: [u8; 32],
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl PinnedHostCertVerifier {
    fn new(expected_sha256: [u8; 32]) -> Self {
        Self {
            expected_sha256,
            algorithms: ring_crypto_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for PinnedHostCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if sha256_bytes(end_entity.as_ref()) != self.expected_sha256 {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

pub fn export_tls_sas_material(conn: &quinn::Connection) -> Result<[u8; 32], TransportError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, b"retrobox-netplay-sas-v1", b"retrobox")
        .map_err(|_| TransportError::HandshakeFailed("TLS exporter unavailable".into()))?;
    Ok(out)
}

fn lobby_transport() -> Arc<quinn::TransportConfig> {
    let mut config = quinn::TransportConfig::default();
    config.keep_alive_interval(Some(std::time::Duration::from_secs(5)));
    Arc::new(config)
}

pub fn build_quic_server_config(
    identity: &RoomIdentity,
) -> Result<quinn::ServerConfig, TransportError> {
    let provider = ring_crypto_provider();
    let cert = CertificateDer::from(identity.cert_der.clone());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.pkcs8_der.clone()));
    let mut server_tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| TransportError::HandshakeFailed(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .map_err(|e| TransportError::HandshakeFailed(e.to_string()))?;
    server_tls.alpn_protocols = vec![NETPLAY_ALPN.to_vec()];
    // 首期严格禁用 0-RTT（v1.0 §5 / v1.1 §1.1）。
    server_tls.max_early_data_size = 0;

    let quic_crypto = QuicServerConfig::try_from(server_tls)
        .map_err(|e| TransportError::HandshakeFailed(format!("quinn server crypto: {e}")))?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(quic_crypto));
    config.transport_config(lobby_transport());
    Ok(config)
}

pub fn build_quic_client_config(
    expected_host_cert_fp: [u8; 32],
) -> Result<quinn::ClientConfig, TransportError> {
    let provider = ring_crypto_provider();
    let mut client_tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| TransportError::HandshakeFailed(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedHostCertVerifier::new(
            expected_host_cert_fp,
        )))
        .with_no_client_auth();
    client_tls.alpn_protocols = vec![NETPLAY_ALPN.to_vec()];
    client_tls.enable_early_data = false;

    let quic_crypto = QuicClientConfig::try_from(client_tls)
        .map_err(|e| TransportError::HandshakeFailed(format!("quinn client crypto: {e}")))?;
    let mut config = quinn::ClientConfig::new(Arc::new(quic_crypto));
    config.transport_config(lobby_transport());
    Ok(config)
}

#[derive(Clone)]
pub struct QuicPeerChannel {
    wake: crate::CoordinatorWake,
    ctrl_tx: mpsc::Sender<(WireHeader, NetMessage)>,
    input_tx: mpsc::Sender<(WireHeader, NetMessage)>,
    recv_rx: Arc<tokio::sync::Mutex<mpsc::Receiver<(StreamKind, WireHeader, NetMessage)>>>,
    pub tls_exporter_32: [u8; 32],
    conn: quinn::Connection,
    tokio_handle: tokio::runtime::Handle,
}

impl QuicPeerChannel {
    pub(crate) fn bind_coordinator(&self) {
        self.wake.bind();
    }

    async fn establish_client(conn: quinn::Connection) -> Result<Self, TransportError> {
        let exporter = export_tls_sas_material(&conn)?;
        let (mut ctrl_send, ctrl_recv) = conn
            .open_bi()
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?;
        tokio::io::AsyncWriteExt::write_all(&mut ctrl_send, &[STREAM_TAG_CONTROL])
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?;
        let (mut input_send, input_recv) = conn
            .open_bi()
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?;
        tokio::io::AsyncWriteExt::write_all(&mut input_send, &[STREAM_TAG_INPUT])
            .await
            .map_err(|e| TransportError::Io(e.to_string()))?;

        // 触发服务端 accept_bi 返回（write_all 写入 tag 字节后等待回读或立即建流）。
        Ok(Self::spawn_pumps(
            conn, exporter, ctrl_send, ctrl_recv, input_send, input_recv,
        ))
    }

    async fn accept_server(conn: quinn::Connection) -> Result<Self, TransportError> {
        let exporter = export_tls_sas_material(&conn)?;
        let mut ctrl_pair = None;
        let mut input_pair = None;
        for _ in 0..2 {
            let (send, mut recv) = conn
                .accept_bi()
                .await
                .map_err(|e| TransportError::Io(e.to_string()))?;
            let mut tag = [0u8; 1];
            tokio::io::AsyncReadExt::read_exact(&mut recv, &mut tag)
                .await
                .map_err(|e| TransportError::Io(e.to_string()))?;
            match tag[0] {
                STREAM_TAG_CONTROL if ctrl_pair.is_none() => ctrl_pair = Some((send, recv)),
                STREAM_TAG_INPUT if input_pair.is_none() => input_pair = Some((send, recv)),
                _ => return Err(TransportError::HandshakeFailed("duplicate or unknown QUIC stream tag".into())),
            }
        }
        let (ctrl_send, ctrl_recv) = ctrl_pair.ok_or(TransportError::Closed)?;
        let (input_send, input_recv) = input_pair.ok_or(TransportError::Closed)?;
        Ok(Self::spawn_pumps(
            conn, exporter, ctrl_send, ctrl_recv, input_send, input_recv,
        ))
    }

    fn spawn_pumps(
        conn: quinn::Connection,
        tls_exporter_32: [u8; 32],
        mut ctrl_send: quinn::SendStream,
        mut ctrl_recv: quinn::RecvStream,
        mut input_send: quinn::SendStream,
        mut input_recv: quinn::RecvStream,
    ) -> Self {
        let (ctrl_tx, mut ctrl_out_rx) = mpsc::channel::<(WireHeader, NetMessage)>(256);
        let (input_tx, mut input_out_rx) = mpsc::channel::<(WireHeader, NetMessage)>(1024);
        let (recv_tx, recv_rx) = mpsc::channel::<(StreamKind, WireHeader, NetMessage)>(1024);

        let writer = conn.clone();
        tokio::spawn(async move {
            while let Some((h, m)) = ctrl_out_rx.recv().await {
                if write_framed(&mut ctrl_send, h, &m).await.is_err() {
                    writer.close(1u32.into(), b"netplay stream write failed");
                    return;
                }
            }
            let _ = ctrl_send.finish();
        });
        let writer = conn.clone();
        tokio::spawn(async move {
            while let Some((h, m)) = input_out_rx.recv().await {
                if write_framed(&mut input_send, h, &m).await.is_err() {
                    writer.close(1u32.into(), b"netplay stream write failed");
                    return;
                }
            }
            let _ = input_send.finish();
        });

        let wake = crate::CoordinatorWake::default();
        let control_wake = wake.clone();
        let input_wake = wake.clone();
        let rtx_c = recv_tx.clone();
        let reader = conn.clone();
        tokio::spawn(async move {
            while let Ok(Some((h, m))) = read_framed(&mut ctrl_recv).await {
                if rtx_c.send((StreamKind::Control, h, m)).await.is_err() {
                    break;
                }
                control_wake.notify();
            }
            reader.close(1u32.into(), b"netplay stream ended");
        });
        let reader = conn.clone();
        tokio::spawn(async move {
            while let Ok(Some((h, m))) = read_framed(&mut input_recv).await {
                if recv_tx.send((StreamKind::Input, h, m)).await.is_err() {
                    break;
                }
                input_wake.notify();
            }
            reader.close(1u32.into(), b"netplay stream ended");
        });

        Self {
            ctrl_tx,
            input_tx,
            wake,
            recv_rx: Arc::new(tokio::sync::Mutex::new(recv_rx)),
            tls_exporter_32,
            conn,
            tokio_handle: tokio::runtime::Handle::current(),
        }
    }

    pub async fn send(
        &self,
        stream: StreamKind,
        header: WireHeader,
        msg: NetMessage,
    ) -> Result<(), TransportError> {
        let tx = match stream {
            StreamKind::Control => &self.ctrl_tx,
            StreamKind::Input => &self.input_tx,
        };
        tx.send((header, msg))
            .await
            .map_err(|_| TransportError::Closed)
    }

    pub fn try_send(
        &self,
        stream: StreamKind,
        header: WireHeader,
        msg: NetMessage,
    ) -> Result<(), TransportError> {
        let tx = match stream {
            StreamKind::Control => &self.ctrl_tx,
            StreamKind::Input => &self.input_tx,
        };
        tx.try_send((header, msg)).map_err(queue_error)
    }

    // 仅由独立协调线程调用。队满时等待同一条消息，禁止后续帧越过它。
    pub(crate) fn send_critical(
        &self, stream: StreamKind, header: WireHeader, msg: NetMessage,
    ) -> Result<(), TransportError> {
        if self.is_closed() {
            return Err(TransportError::Closed);
        }
        let tx = match stream {
            StreamKind::Control => &self.ctrl_tx,
            StreamKind::Input => &self.input_tx,
        };
        let result = enqueue_critical(tx, (header, msg), std::time::Duration::from_millis(50));
        if result.is_err() {
            self.close(1, b"netplay send failed");
        }
        result
    }

    pub async fn recv(&self) -> Option<(StreamKind, WireHeader, NetMessage)> {
        self.recv_rx.lock().await.recv().await
    }

    pub fn try_recv(&self) -> Option<(StreamKind, WireHeader, NetMessage)> {
        self.recv_rx.try_lock().ok()?.try_recv().ok()
    }

    pub fn close(&self, code: u32, reason: &[u8]) {
        self.conn.close(code.into(), reason);
    }

    /// 延后 40ms 再发 QUIC `CONNECTION_CLOSE`，确保先写入控制流的 `Reject` 报文有足够机会落线送达对端。
    pub fn close_after_flush(&self, code: u32, reason: &'static [u8]) {
        let ch = self.clone();
        self.tokio_handle.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            ch.close(code, reason);
        });
    }

    pub fn is_closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }
}

pub struct QuicLanHost {
    endpoint: quinn::Endpoint,
    pub local_addr: SocketAddr,
    pub cert_fingerprint: [u8; 32],
}

impl QuicLanHost {
    pub fn bind(bind_addr: SocketAddr, identity: &RoomIdentity) -> Result<Self, TransportError> {
        if !is_allowed_lan_ip(bind_addr.ip()) {
            return Err(TransportError::DisallowedAddress(bind_addr));
        }
        let srv_cfg = build_quic_server_config(identity)?;
        let endpoint = quinn::Endpoint::server(srv_cfg, bind_addr)
            .map_err(|e| TransportError::Io(e.to_string()))?;
        let local_addr = endpoint
            .local_addr()
            .map_err(|e| TransportError::Io(e.to_string()))?;
        Ok(Self {
            endpoint,
            local_addr,
            cert_fingerprint: identity.cert_fingerprint,
        })
    }

    pub async fn accept_incoming(&self) -> Result<quinn::Incoming, TransportError> {
        self.endpoint
            .accept()
            .await
            .ok_or(TransportError::Closed)
    }

    pub async fn finish_accept(
        incoming: quinn::Incoming,
    ) -> Result<(SocketAddr, QuicPeerChannel), TransportError> {
        let conn = incoming
            .await
            .map_err(|e| TransportError::HandshakeFailed(e.to_string()))?;
        let peer_addr = conn.remote_address();
        if !is_allowed_lan_ip(peer_addr.ip()) {
            conn.close(1u32.into(), b"disallowed address");
            return Err(TransportError::DisallowedAddress(peer_addr));
        }
        let channel = QuicPeerChannel::accept_server(conn).await?;
        Ok((peer_addr, channel))
    }

    pub async fn accept_peer(&self) -> Result<(SocketAddr, QuicPeerChannel), TransportError> {
        let incoming = self.accept_incoming().await?;
        Self::finish_accept(incoming).await
    }

    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"host closed");
    }
}

pub struct QuicLanGuest;

impl QuicLanGuest {
    pub async fn connect(
        server_addr: SocketAddr,
        expected_host_cert_fp: [u8; 32],
    ) -> Result<QuicPeerChannel, TransportError> {
        if !is_allowed_lan_ip(server_addr.ip()) || server_addr.port() == 0 {
            return Err(TransportError::DisallowedAddress(server_addr));
        }
        let bind_ip: SocketAddr = if server_addr.is_ipv4() {
            "0.0.0.0:0".parse().unwrap()
        } else {
            "[::]:0".parse().unwrap()
        };
        let mut endpoint =
            quinn::Endpoint::client(bind_ip).map_err(|e| TransportError::Io(e.to_string()))?;
        endpoint.set_default_client_config(build_quic_client_config(expected_host_cert_fp)?);
        let connecting = endpoint
            .connect(server_addr, "retrobox.lan")
            .map_err(|e| TransportError::HandshakeFailed(e.to_string()))?;
        let conn = connecting.await.map_err(|e| {
            let s = e.to_string();
            if s.contains("ApplicationVerificationFailure") || s.contains("invalid peer certificate")
            {
                TransportError::CertificateMismatch
            } else {
                TransportError::HandshakeFailed(s)
            }
        })?;
        QuicPeerChannel::establish_client(conn).await
    }
}

fn queue_error<T>(err: mpsc::error::TrySendError<T>) -> TransportError {
    match err {
        mpsc::error::TrySendError::Full(_) => TransportError::QueueFull,
        mpsc::error::TrySendError::Closed(_) => TransportError::Closed,
    }
}

fn enqueue_critical<T>(
    tx: &mpsc::Sender<T>,
    mut value: T,
    budget: std::time::Duration,
) -> Result<(), TransportError> {
    let started = std::time::Instant::now();
    loop {
        match tx.try_send(value) {
            Ok(()) => return Ok(()),
            Err(mpsc::error::TrySendError::Full(item)) if started.elapsed() < budget => {
                value = item;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(err) => return Err(queue_error(err)),
        }
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn full_stream_preserves_order_or_reports_failure() {
        let (tx, mut rx) = mpsc::channel(1);
        tx.try_send(1).unwrap();
        assert!(matches!(
            enqueue_critical(&tx, 2, Duration::from_millis(5)),
            Err(TransportError::QueueFull)
        ));
        let consumer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            assert_eq!(rx.blocking_recv(), Some(1));
            assert_eq!(rx.blocking_recv(), Some(2));
        });
        enqueue_critical(&tx, 2, Duration::from_secs(1)).unwrap();
        consumer.join().unwrap();
        assert!(matches!(
            enqueue_critical(&tx, 3, Duration::ZERO),
            Err(TransportError::Closed)
        ));
    }

    #[test]
    fn critical_packets_wait_in_order_and_stalled_stream_closes_both_peers() {
        use crate::protocol::PauseReason;
        use retrobox_domain::netplay::{NetplayPortInput, NETPLAY_PORTS};

        let runtime = NetplayAsyncRuntime::start("test-backpressure").unwrap();
        for blocked in [StreamKind::Input, StreamKind::Control] {
            let (_endpoint, host, mut guest) = runtime.run_blocking(async {
                let identity = RoomIdentity::generate_ephemeral().unwrap();
                let endpoint = QuicLanHost::bind("127.0.0.1:0".parse().unwrap(), &identity).unwrap();
                let connect = tokio::spawn(QuicLanGuest::connect(
                    endpoint.local_addr,
                    identity.cert_fingerprint,
                ));
                let (_, host) = endpoint.accept_peer().await.unwrap();
                (endpoint, host, connect.await.unwrap().unwrap())
            });
            // Replace just the outbound queues, leaving the real connection and
            // both pumps alive so that the peer must observe a transport close.
            let _original = guest.clone();
            let (tx, mut rx) = mpsc::channel(1);
            match blocked {
                StreamKind::Input => guest.input_tx = tx,
                StreamKind::Control => guest.ctrl_tx = tx,
            }
            let packets = [
                NetMessage::Input {
                    epoch: 1,
                    target_frame: 2,
                    seat: 1,
                    port_input: NetplayPortInput::default(),
                },
                NetMessage::Commit {
                    epoch: 1,
                    frame: 2,
                    ports: [NetplayPortInput::default(); NETPLAY_PORTS],
                },
                NetMessage::Digest {
                    epoch: 1,
                    checkpoint_frame: 59,
                    input_chain_sha256: [0; 32],
                    state_sha256: [1; 32],
                    sram_sha256: [2; 32],
                },
                NetMessage::PauseAt {
                    epoch: 1,
                    barrier_frame: 59,
                    reason: PauseReason::UserMenu,
                },
                NetMessage::Resume {
                    prev_epoch: 1,
                    new_epoch: 2,
                    barrier_frame: 59,
                    new_delay: 3,
                    start_delay_ms: 0,
                },
            ];
            for msg in packets
                .into_iter()
                .filter(|m| m.msg_type().stream_kind() == blocked)
            {
                let header = WireHeader {
                    major: crate::PROTOCOL_MAJOR,
                    msg_type: msg.msg_type(),
                    room_id: [1; 16],
                    epoch: 1,
                    seq: 1,
                };
                guest.try_send(blocked, header, msg.clone()).unwrap();
                assert_eq!(
                    guest.try_send(blocked, header, msg.clone()),
                    Err(TransportError::QueueFull)
                );
                let next = WireHeader { seq: 2, ..header };
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        std::thread::sleep(Duration::from_millis(3));
                        assert_eq!(rx.blocking_recv(), Some((header, msg.clone())));
                    });
                    guest.send_critical(blocked, next, msg.clone()).unwrap();
                });
                assert_eq!(rx.try_recv().unwrap(), (next, msg));
            }
            let msg = match blocked {
                StreamKind::Input => NetMessage::Progress {
                    epoch: 1,
                    local_executed_frame: 60,
                },
                StreamKind::Control => NetMessage::Leave {
                    reason: "done".into(),
                },
            };
            let header = WireHeader {
                major: crate::PROTOCOL_MAJOR,
                msg_type: msg.msg_type(),
                room_id: [1; 16],
                epoch: 1,
                seq: 3,
            };
            guest.try_send(blocked, header, msg.clone()).unwrap();
            assert_eq!(
                guest.send_critical(blocked, header, msg),
                Err(TransportError::QueueFull)
            );
            assert!(guest.is_closed());
            let until = std::time::Instant::now() + Duration::from_secs(2);
            while !host.is_closed() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(host.is_closed());
        }
    }
}
