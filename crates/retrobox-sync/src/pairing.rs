use crate::crypto::EnvelopeKey;
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    ChaCha20Poly1305, Key as AeadKey, Nonce,
};
use rand::{Rng, RngCore};
use retrobox_domain::credentials::CredentialStore;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PORT: u16 = 38471;
pub const PRESENCE_PORT: u16 = 38472;
const TIMEOUT: Duration = Duration::from_secs(10);
const META_TIMEOUT: Duration = Duration::from_millis(800);
pub const KEY: &str = "lan-v2";
const PRESENCE_REQ_AAD: &[u8] = b"retrobox-presence-req-v1";
const PRESENCE_RSP_AAD: &[u8] = b"retrobox-presence-rsp-v1";
type Result<T> = std::result::Result<T, &'static str>;

fn allowed(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerMeta {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub presence_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairedDeviceRecord {
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub last_ip: String,
    pub presence_port: u16,
    pub role: String,
    pub paired_at_unix_s: u64,
    pub last_seen_unix_s: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairedDeviceStatus {
    pub record: PairedDeviceRecord,
    pub online: bool,
    pub rtt_ms: Option<u32>,
}

fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn sanitize_field(raw: &str, max_chars: usize, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '\t' && *c != '\n' && *c != '\r')
        .take(max_chars)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn current_platform_tag() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "android") {
        "Android"
    } else {
        "Linux"
    }
}

pub fn default_device_name() -> String {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(v) = std::env::var(key) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return sanitize_field(trimmed, 40, "RetroBox");
            }
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return sanitize_field(trimmed, 40, "Mac");
            }
        }
    }
    if cfg!(target_os = "android") {
        "RetroBox Android".to_owned()
    } else {
        "RetroBox Desktop".to_owned()
    }
}

pub fn ensure_local_identity(
    root: &Path,
    preferred_name: &str,
    platform: &str,
    presence_port: u16,
) -> PeerMeta {
    let _ = fs::create_dir_all(root);
    let path = root.join("pairing-device-id-v1.txt");
    let existing = fs::read_to_string(&path).ok().and_then(|s| {
        let id = sanitize_field(&s, 48, "");
        (id.len() >= 12 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .then_some(id)
    });
    let device_id = existing.unwrap_or_else(|| {
        let id = format!("{:032x}", rand::random::<u128>());
        let _ = atomic_write_bytes(&path, id.as_bytes());
        id
    });
    PeerMeta {
        device_id,
        device_name: sanitize_field(preferred_name, 40, "RetroBox"),
        platform: sanitize_field(platform, 16, current_platform_tag()),
        presence_port: if presence_port == 0 {
            PRESENCE_PORT
        } else {
            presence_port
        },
    }
}

fn paired_devices_path(root: &Path) -> PathBuf {
    root.join("paired-devices-v1.tsv")
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::result::Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "无法创建同步状态目录".to_owned())?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|_| "无法写入设备列表".to_owned())?;
    fs::rename(&tmp, path).map_err(|_| "无法保存设备列表".to_owned())
}

pub fn load_paired_devices(root: &Path) -> Vec<PairedDeviceRecord> {
    let Ok(raw) = fs::read_to_string(paired_devices_path(root)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 8 {
            continue;
        }
        let Ok(presence_port) = cols[4].parse::<u16>() else {
            continue;
        };
        let Ok(paired_at_unix_s) = cols[6].parse::<u64>() else {
            continue;
        };
        let Ok(last_seen_unix_s) = cols[7].parse::<u64>() else {
            continue;
        };
        let device_id = sanitize_field(cols[0], 48, "");
        if device_id.is_empty() {
            continue;
        }
        out.push(PairedDeviceRecord {
            device_id,
            device_name: sanitize_field(cols[1], 40, "RetroBox"),
            platform: sanitize_field(cols[2], 16, "Device"),
            last_ip: sanitize_field(cols[3], 45, ""),
            presence_port: if presence_port == 0 {
                PRESENCE_PORT
            } else {
                presence_port
            },
            role: sanitize_field(cols[5], 12, "peer"),
            paired_at_unix_s,
            last_seen_unix_s,
        });
    }
    out.sort_by(|a, b| {
        b.last_seen_unix_s
            .cmp(&a.last_seen_unix_s)
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
    out
}

pub fn save_paired_devices(
    root: &Path,
    list: &[PairedDeviceRecord],
) -> std::result::Result<(), String> {
    let mut buf = String::from("v1\n");
    for d in list {
        buf.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            sanitize_field(&d.device_id, 48, "peer"),
            sanitize_field(&d.device_name, 40, "RetroBox"),
            sanitize_field(&d.platform, 16, "Device"),
            sanitize_field(&d.last_ip, 45, ""),
            if d.presence_port == 0 {
                PRESENCE_PORT
            } else {
                d.presence_port
            },
            sanitize_field(&d.role, 12, "peer"),
            d.paired_at_unix_s,
            d.last_seen_unix_s,
        ));
    }
    atomic_write_bytes(&paired_devices_path(root), buf.as_bytes())
}

pub fn upsert_paired_device(
    root: &Path,
    dev: PairedDeviceRecord,
) -> std::result::Result<Vec<PairedDeviceRecord>, String> {
    let mut list = load_paired_devices(root);
    // 同 IP 且为 legacy fallback ID (`peer-<ip>`) 时平滑升级为真实 device_id
    list.retain(|item| {
        !(item.device_id.starts_with("peer-") && item.last_ip == dev.last_ip && item.device_id != dev.device_id)
    });
    if let Some(existing) = list.iter_mut().find(|d| d.device_id == dev.device_id) {
        existing.device_name = dev.device_name;
        existing.platform = dev.platform;
        if !dev.last_ip.is_empty() {
            existing.last_ip = dev.last_ip;
        }
        if dev.presence_port != 0 {
            existing.presence_port = dev.presence_port;
        }
        existing.role = dev.role;
        existing.last_seen_unix_s = dev.last_seen_unix_s.max(existing.last_seen_unix_s);
    } else {
        list.push(dev);
    }
    list.sort_by(|a, b| {
        b.last_seen_unix_s
            .cmp(&a.last_seen_unix_s)
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
    save_paired_devices(root, &list)?;
    Ok(list)
}

pub fn remove_paired_device(
    root: &Path,
    device_id: &str,
) -> std::result::Result<(Option<PairedDeviceRecord>, Vec<PairedDeviceRecord>), String> {
    let mut list = load_paired_devices(root);
    let removed = list
        .iter()
        .position(|d| d.device_id == device_id)
        .map(|idx| list.remove(idx));
    save_paired_devices(root, &list)?;
    Ok((removed, list))
}

pub fn clear_paired_devices(root: &Path) -> std::result::Result<(), String> {
    let path = paired_devices_path(root);
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

fn encode_meta_frame(meta: &PeerMeta) -> String {
    format!(
        "meta-v1\t{}\t{}\t{}\t{}",
        sanitize_field(&meta.device_id, 48, "peer"),
        sanitize_field(&meta.device_name, 40, "RetroBox"),
        sanitize_field(&meta.platform, 16, "Device"),
        if meta.presence_port == 0 {
            PRESENCE_PORT
        } else {
            meta.presence_port
        }
    )
}

fn decode_meta_frame(bytes: &[u8], peer_ip: Ipv4Addr, role: &str) -> Option<PairedDeviceRecord> {
    let text = std::str::from_utf8(bytes).ok()?;
    let cols: Vec<&str> = text.split('\t').collect();
    if cols.len() < 5 || cols[0] != "meta-v1" {
        return None;
    }
    let now = now_unix_s();
    let port = cols[4].parse::<u16>().unwrap_or(PRESENCE_PORT);
    Some(PairedDeviceRecord {
        device_id: sanitize_field(cols[1], 48, &format!("peer-{peer_ip}")),
        device_name: sanitize_field(cols[2], 40, &peer_ip.to_string()),
        platform: sanitize_field(cols[3], 16, "Device"),
        last_ip: peer_ip.to_string(),
        presence_port: if port == 0 { PRESENCE_PORT } else { port },
        role: role.to_owned(),
        paired_at_unix_s: now,
        last_seen_unix_s: now,
    })
}

fn fallback_peer_record(peer_ip: Ipv4Addr, role: &str) -> PairedDeviceRecord {
    let now = now_unix_s();
    PairedDeviceRecord {
        device_id: format!("peer-{peer_ip}"),
        device_name: peer_ip.to_string(),
        platform: "LAN".to_owned(),
        last_ip: peer_ip.to_string(),
        presence_port: PRESENCE_PORT,
        role: role.to_owned(),
        paired_at_unix_s: now,
        last_seen_unix_s: now,
    }
}

pub struct Invitation {
    listener: TcpListener,
    pub code: String,
    pub address: String,
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    expires: Instant,
}
impl Invitation {
    pub fn new() -> Result<Self> {
        // Route lookup only. UDP connect does not send a packet.
        let route = UdpSocket::bind("0.0.0.0:0").map_err(|_| "network")?;
        route.connect("192.0.2.1:80").map_err(|_| "network")?;
        let std::net::IpAddr::V4(ip) = route.local_addr().map_err(|_| "network")?.ip() else {
            return Err("network");
        };
        if !allowed(ip) {
            return Err("network");
        }
        Self::bind(ip, PORT)
    }
    /// 指定绑定的局域网/回环 IPv4 地址建立一次性配对监听（拒绝公网地址）。
    pub fn bind_ip(ip: Ipv4Addr) -> Result<Self> {
        if !allowed(ip) {
            return Err("network");
        }
        Self::bind(ip, PORT)
    }
    #[cfg(debug_assertions)]
    pub fn loopback_fixture() -> Result<Self> {
        Self::bind(Ipv4Addr::LOCALHOST, PORT)
    }
    fn bind(ip: Ipv4Addr, port: u16) -> Result<Self> {
        let listener = TcpListener::bind((ip, port)).map_err(|_| "network")?;
        listener.set_nonblocking(true).map_err(|_| "network")?;
        Ok(Self {
            listener,
            address: ip.to_string(),
            code: format!("{:06}", rand::thread_rng().gen_range(0..1_000_000)),
            cancelled: Default::default(),
            expires: Instant::now() + Duration::from_secs(300),
        })
    }
    pub fn serve(self, store: &dyn CredentialStore) -> Result<()> {
        self.serve_inner(store, None).map(|_| ())
    }

    pub fn serve_with_meta(
        self,
        store: &dyn CredentialStore,
        local: &PeerMeta,
    ) -> Result<Option<PairedDeviceRecord>> {
        self.serve_inner(store, Some(local))
    }

    fn serve_inner(
        self,
        store: &dyn CredentialStore,
        local: Option<&PeerMeta>,
    ) -> Result<Option<PairedDeviceRecord>> {
        loop {
            if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Err("cancelled");
            }
            if Instant::now() >= self.expires {
                return Err("expired");
            }
            match self.listener.accept() {
                Ok((mut stream, peer)) => {
                    let peer_ip = match peer.ip() {
                        std::net::IpAddr::V4(ip) if allowed(ip) => ip,
                        _ => continue,
                    };
                    // Consume the invitation even on failed authentication.
                    drop(self.listener);
                    stream.set_nonblocking(false).map_err(|_| "network")?;
                    let session = exchange(&mut stream, &self.code, true)?;
                    if receive(&mut stream, &session)? != b"join-v2" {
                        return Err("invalid");
                    }
                    if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                        return Err("cancelled");
                    }
                    if Instant::now() >= self.expires {
                        return Err("expired");
                    }
                    let secret = match store.get(KEY).map_err(|_| "storage")? {
                        Some(key) => key,
                        None => {
                            let key = new_key();
                            store.set(KEY, &key).map_err(|_| "storage")?;
                            key
                        }
                    };
                    if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                        return Err("cancelled");
                    }
                    if Instant::now() >= self.expires {
                        return Err("expired");
                    }
                    send(&mut stream, &session, secret.as_bytes())?;
                    if receive(&mut stream, &session)? != b"stored-v2" {
                        return Err("invalid");
                    }
                    let Some(meta) = local else {
                        return Ok(None);
                    };
                    let _ = send(&mut stream, &session, encode_meta_frame(meta).as_bytes());
                    let _ = stream.set_read_timeout(Some(META_TIMEOUT));
                    let rec = receive(&mut stream, &session)
                        .ok()
                        .and_then(|bytes| decode_meta_frame(&bytes, peer_ip, "peer"))
                        .unwrap_or_else(|| fallback_peer_record(peer_ip, "peer"));
                    return Ok(Some(rec));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(80))
                }
                Err(_) => return Err("network"),
            }
        }
    }
}

pub fn join(address: &str, code: &str, store: &dyn CredentialStore) -> Result<()> {
    join_inner(address, code, store, None).map(|_| ())
}

pub fn join_with_meta(
    address: &str,
    code: &str,
    store: &dyn CredentialStore,
    local: &PeerMeta,
) -> Result<Option<PairedDeviceRecord>> {
    join_inner(address, code, store, Some(local))
}

fn join_inner(
    address: &str,
    code: &str,
    store: &dyn CredentialStore,
    local: Option<&PeerMeta>,
) -> Result<Option<PairedDeviceRecord>> {
    let ip = address.trim().parse::<Ipv4Addr>().map_err(|_| "invalid")?;
    if !allowed(ip) {
        return Err("invalid");
    }
    connect_inner(SocketAddrV4::new(ip, PORT), code, store, local)
}

#[cfg(test)]
fn connect(address: SocketAddrV4, code: &str, store: &dyn CredentialStore) -> Result<()> {
    connect_inner(address, code, store, None).map(|_| ())
}

fn connect_inner(
    address: SocketAddrV4,
    code: &str,
    store: &dyn CredentialStore,
    local: Option<&PeerMeta>,
) -> Result<Option<PairedDeviceRecord>> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid");
    }
    let mut stream = TcpStream::connect_timeout(&address.into(), TIMEOUT).map_err(|_| "network")?;
    let session = exchange(&mut stream, code, false)?;
    send(&mut stream, &session, b"join-v2")?;
    let key = String::from_utf8(receive(&mut stream, &session)?).map_err(|_| "invalid")?;
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid");
    }
    match store.get(KEY).map_err(|_| "storage")? {
        Some(old) if old != key => return Err("different"),
        None => store.set(KEY, &key).map_err(|_| "storage")?,
        _ => {}
    }
    send(&mut stream, &session, b"stored-v2")?;
    let Some(meta) = local else {
        return Ok(None);
    };
    let _ = send(&mut stream, &session, encode_meta_frame(meta).as_bytes());
    let _ = stream.set_read_timeout(Some(META_TIMEOUT));
    let rec = receive(&mut stream, &session)
        .ok()
        .and_then(|bytes| decode_meta_frame(&bytes, *address.ip(), "host"))
        .unwrap_or_else(|| fallback_peer_record(*address.ip(), "host"));
    Ok(Some(rec))
}

/// 移除本机配对记录（SYNC-009：解绑后本地不再保留旧配对密钥）。
pub fn unpair(store: &dyn CredentialStore) -> std::result::Result<(), String> {
    store.delete(KEY)
}

pub(crate) fn new_key() -> String {
    format!("{:032x}{:032x}", rand::random::<u128>(), rand::random::<u128>())
}

/// 轮换配对/加密密钥（SYNC-009：丢弃旧密钥并写入新的 256-bit 随机密钥）。
pub fn rotate_key(store: &dyn CredentialStore) -> std::result::Result<String, String> {
    let key = new_key();
    store.set(KEY, &key)?;
    Ok(key)
}

fn exchange(stream: &mut TcpStream, code: &str, host: bool) -> Result<EnvelopeKey> {
    stream
        .set_read_timeout(Some(TIMEOUT))
        .map_err(|_| "network")?;
    stream
        .set_write_timeout(Some(TIMEOUT))
        .map_err(|_| "network")?;
    let a = Identity::new(b"RetroBox-v2-host");
    let b = Identity::new(b"RetroBox-v2-peer");
    let password = Password::new(code.as_bytes());
    let (state, message) = if host {
        Spake2::<Ed25519Group>::start_a(&password, &a, &b)
    } else {
        Spake2::<Ed25519Group>::start_b(&password, &a, &b)
    };
    stream.write_all(&message).map_err(|_| "network")?;
    let mut other = vec![0; message.len()];
    stream.read_exact(&mut other).map_err(|_| "invalid")?;
    Ok(EnvelopeKey::from_password(
        state.finish(&other).map_err(|_| "invalid")?,
    ))
}
fn send(stream: &mut TcpStream, key: &EnvelopeKey, data: &[u8]) -> Result<()> {
    let frame = key.encrypt(data).map_err(|_| "invalid")?;
    stream
        .write_all(&(frame.len() as u16).to_be_bytes())
        .and_then(|_| stream.write_all(&frame))
        .map_err(|_| "network")
}
fn receive(stream: &mut TcpStream, key: &EnvelopeKey) -> Result<Vec<u8>> {
    let mut size = [0; 2];
    stream.read_exact(&mut size).map_err(|_| "invalid")?;
    let n = u16::from_be_bytes(size) as usize;
    if n > 512 {
        return Err("invalid");
    }
    let mut frame = vec![0; n];
    stream.read_exact(&mut frame).map_err(|_| "invalid")?;
    key.decrypt(&frame).map_err(|_| "invalid")
}

fn decode_hex_key_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.trim().as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = (bytes[i * 2] as char).to_digit(16)? as u8;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16)? as u8;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn seal_presence_packet(key: &[u8; 32], aad: &[u8], body: &[u8]) -> Option<Vec<u8>> {
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let cipher = ChaCha20Poly1305::new(AeadKey::from_slice(key));
    let ct = cipher.encrypt(Nonce::from_slice(&nonce), Payload { msg: body, aad }).ok()?;
    let mut out = Vec::with_capacity(4 + 12 + ct.len());
    out.extend_from_slice(b"RBPR");
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Some(out)
}

fn open_presence_packet(key: &[u8; 32], aad: &[u8], packet: &[u8]) -> Option<Vec<u8>> {
    if packet.len() < 4 + 12 + 16 || packet.len() > 512 || &packet[..4] != b"RBPR" {
        return None;
    }
    let nonce = &packet[4..16];
    let cipher = ChaCha20Poly1305::new(AeadKey::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: &packet[16..], aad })
        .ok()
}

/// 局域网配对在线状态监听应答器（持有当前共享配对密钥才能解密请求并签发回执）。
pub struct PresenceServer {
    stop: Arc<AtomicBool>,
    port: u16,
    shared_key_hex: Arc<Mutex<Option<String>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl PresenceServer {
    pub fn start(
        identity: PeerMeta,
        initial_key_hex: Option<String>,
        preferred_port: u16,
    ) -> Option<Self> {
        let bind_port = if preferred_port == 0 {
            0
        } else {
            preferred_port
        };
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, bind_port))
            .or_else(|_| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)))
            .ok()?;
        let port = socket.local_addr().ok()?.port();
        let _ = socket.set_read_timeout(Some(Duration::from_millis(250)));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let shared_key_hex = Arc::new(Mutex::new(initial_key_hex));
        let key_bg = Arc::clone(&shared_key_hex);
        let meta = PeerMeta {
            presence_port: port,
            ..identity
        };
        let handle = std::thread::Builder::new()
            .name("retrobox-pair-presence".into())
            .spawn(move || {
                let mut buf = [0u8; 512];
                while !stop_bg.load(Ordering::Acquire) {
                    let Ok((len, src)) = socket.recv_from(&mut buf) else {
                        continue;
                    };
                    let ip_ok = match src {
                        SocketAddr::V4(v4) => allowed(*v4.ip()),
                        SocketAddr::V6(_) => false,
                    };
                    if !ip_ok {
                        continue;
                    }
                    let key_bytes = {
                        let guard = key_bg.lock().unwrap();
                        guard.as_deref().and_then(decode_hex_key_32)
                    };
                    let Some(key_bytes) = key_bytes else {
                        continue;
                    };
                    let Some(plain) = open_presence_packet(&key_bytes, PRESENCE_REQ_AAD, &buf[..len]) else {
                        continue;
                    };
                    let Ok(text) = std::str::from_utf8(&plain) else {
                        continue;
                    };
                    let cols: Vec<&str> = text.split('\t').collect();
                    if cols.len() < 3 || cols[0] != "REQ1" || cols[2] == meta.device_id {
                        continue;
                    }
                    let rsp = format!(
                        "RSP1\t{}\t{}\t{}\t{}\t{}",
                        sanitize_field(cols[1], 32, ""),
                        meta.device_id,
                        meta.device_name,
                        meta.platform,
                        meta.presence_port
                    );
                    if let Some(pkt) = seal_presence_packet(&key_bytes, PRESENCE_RSP_AAD, rsp.as_bytes()) {
                        let _ = socket.send_to(&pkt, src);
                    }
                }
            })
            .ok()?;
        Some(Self {
            stop,
            port,
            shared_key_hex,
            handle: Some(handle),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn update_key(&self, key_hex: Option<String>) {
        *self.shared_key_hex.lock().unwrap() = key_hex;
    }
}

impl Drop for PresenceServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// 在后台批量探测已配对设备的真实局域网在线状态（基于当前配对密钥做双向 AEAD 质询）。
pub fn probe_paired_devices(
    local_device_id: &str,
    key_hex: Option<&str>,
    records: &mut [PairedDeviceRecord],
    timeout: Duration,
) -> Vec<PairedDeviceStatus> {
    let mut results: Vec<PairedDeviceStatus> = records
        .iter()
        .cloned()
        .map(|record| PairedDeviceStatus {
            record,
            online: false,
            rtt_ms: None,
        })
        .collect();
    let Some(key_bytes) = key_hex.and_then(decode_hex_key_32) else {
        return results;
    };
    if records.is_empty() {
        return results;
    }
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return results;
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(60)));
    let mut pending: HashMap<String, (usize, Instant)> = HashMap::new();
    for (idx, dev) in records.iter().enumerate() {
        let Ok(ip) = dev.last_ip.trim().parse::<Ipv4Addr>() else {
            continue;
        };
        if !allowed(ip) {
            continue;
        }
        let nonce_hex = format!("{:016x}", rand::random::<u64>());
        let body = format!("REQ1\t{nonce_hex}\t{}", sanitize_field(local_device_id, 48, "self"));
        let Some(pkt) = seal_presence_packet(&key_bytes, PRESENCE_REQ_AAD, body.as_bytes()) else {
            continue;
        };
        let sent_at = Instant::now();
        let port = if dev.presence_port == 0 { PRESENCE_PORT } else { dev.presence_port };
        let _ = socket.send_to(&pkt, SocketAddrV4::new(ip, port));
        if port != PRESENCE_PORT {
            let _ = socket.send_to(&pkt, SocketAddrV4::new(ip, PRESENCE_PORT));
        }
        pending.insert(nonce_hex, (idx, sent_at));
    }
    let deadline = Instant::now() + timeout.max(Duration::from_millis(80));
    let mut buf = [0u8; 512];
    let now = now_unix_s();
    while !pending.is_empty() && Instant::now() < deadline {
        let Ok((len, src)) = socket.recv_from(&mut buf) else {
            continue;
        };
        let Some(plain) = open_presence_packet(&key_bytes, PRESENCE_RSP_AAD, &buf[..len]) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&plain) else {
            continue;
        };
        let cols: Vec<&str> = text.split('\t').collect();
        if cols.len() < 6 || cols[0] != "RSP1" {
            continue;
        }
        let Some((idx, sent_at)) = pending.remove(cols[1]) else {
            continue;
        };
        let resp_id = sanitize_field(cols[2], 48, "");
        let resp_name = sanitize_field(cols[3], 40, "");
        let resp_plat = sanitize_field(cols[4], 16, "");
        let resp_port = cols[5].parse::<u16>().unwrap_or(PRESENCE_PORT);
        let rtt_ms = sent_at.elapsed().as_millis().min(9_999) as u32;
        if let Some(dev) = records.get_mut(idx) {
            if dev.device_id.starts_with("peer-") && !resp_id.is_empty() {
                dev.device_id = resp_id;
            }
            if !resp_name.is_empty() {
                dev.device_name = resp_name;
            }
            if !resp_plat.is_empty() {
                dev.platform = resp_plat;
            }
            if let SocketAddr::V4(v4) = src {
                dev.last_ip = v4.ip().to_string();
            }
            if resp_port != 0 {
                dev.presence_port = resp_port;
            }
            dev.last_seen_unix_s = now;
            results[idx].record = dev.clone();
        }
        results[idx].online = true;
        results[idx].rtt_ms = Some(rtt_ms);
    }
    results
}

#[cfg(test)]
pub(crate) fn pair_loopback(host: &dyn CredentialStore, peer: &dyn CredentialStore) {
    let invite = Invitation::bind(Ipv4Addr::LOCALHOST, 0).unwrap();
    let std::net::SocketAddr::V4(addr) = invite.listener.local_addr().unwrap() else {
        unreachable!();
    };
    let code = invite.code.clone();
    std::thread::scope(|scope| {
        let server = scope.spawn(move || invite.serve(host));
        connect(addr, &code, peer).unwrap();
        server.join().unwrap().unwrap();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[derive(Default)]
    struct Store(Mutex<Option<String>>);
    impl CredentialStore for Store {
        fn get(&self, _: &str) -> std::result::Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn set(&self, _: &str, v: &str) -> std::result::Result<(), String> {
            *self.0.lock().unwrap() = Some(v.into());
            Ok(())
        }
        fn delete(&self, _: &str) -> std::result::Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }
    #[test]
    fn paired_devices_share_key_and_code_cannot_be_reused() {
        for wrong in [false, true] {
            let invite = Invitation::bind(Ipv4Addr::LOCALHOST, 0).unwrap();
            let std::net::SocketAddr::V4(addr) = invite.listener.local_addr().unwrap() else {
                unreachable!()
            };
            let mut code = invite.code.clone();
            if wrong {
                code.replace_range(0..1, if code.starts_with('0') { "1" } else { "0" });
            }
            let host = std::thread::spawn(move || {
                let s = Store::default();
                (invite.serve(&s), s.get(KEY).unwrap())
            });
            let peer = Store::default();
            assert_eq!(connect(addr, &code, &peer).is_ok(), !wrong);
            let (result, key) = host.join().unwrap();
            assert_eq!(result.is_ok(), !wrong);
            assert_eq!(key.is_some(), !wrong);
            assert_eq!(key, peer.get(KEY).unwrap());
            assert!(connect(addr, &code, &peer).is_err());
        }
    }
    #[test]
    fn expired_invitation_fails() {
        let mut invite = Invitation::bind(Ipv4Addr::LOCALHOST, 0).unwrap();
        invite.expires = Instant::now();
        assert_eq!(invite.serve(&Store::default()), Err("expired"));
    }

    #[test]
    fn cancelled_invitation_keeps_existing_key() {
        let invite = Invitation::bind(Ipv4Addr::LOCALHOST, 0).unwrap();
        invite
            .cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        let store = Store::default();
        store.set(KEY, "old").unwrap();
        assert_eq!(invite.serve(&store), Err("cancelled"));
        assert_eq!(store.get(KEY).unwrap().as_deref(), Some("old"));
    }

    #[test]
    fn unpair_and_rotate_key_update_credential_store() {
        let store = Store::default();
        let first = rotate_key(&store).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(store.get(KEY).unwrap().as_deref(), Some(first.as_str()));

        let second = rotate_key(&store).unwrap();
        assert_eq!(second.len(), 64);
        assert_ne!(first, second);
        assert_eq!(store.get(KEY).unwrap().as_deref(), Some(second.as_str()));

        unpair(&store).unwrap();
        assert_eq!(store.get(KEY).unwrap(), None);
    }

    #[test]
    fn bind_ip_rejects_public_and_accepts_private_or_loopback() {
        assert_eq!(Invitation::bind_ip(Ipv4Addr::new(8, 8, 8, 8)).err(), Some("network"));
        let invite = Invitation::bind(Ipv4Addr::LOCALHOST, 0).unwrap();
        assert_eq!(invite.address, "127.0.0.1");
        assert!(allowed(Ipv4Addr::new(192, 168, 1, 20)));
        assert!(!allowed(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn presence_server_probes_online_detects_rotation_and_removes_device() {
        let dir = tempfile::tempdir().unwrap();
        let host_root = dir.path().join("host");
        let peer_root = dir.path().join("peer");
        let host_store = Store::default();
        let peer_store = Store::default();

        let shared_key = new_key();
        host_store.set(KEY, &shared_key).unwrap();
        peer_store.set(KEY, &shared_key).unwrap();

        let host_meta = ensure_local_identity(&host_root, "Desktop-Host", "macOS", 0);
        let peer_meta_init = ensure_local_identity(&peer_root, "Pixel-Test", "Android", 0);

        let peer_srv =
            PresenceServer::start(peer_meta_init.clone(), Some(shared_key.clone()), 0).unwrap();
        let peer_port = peer_srv.port();

        upsert_paired_device(
            &host_root,
            PairedDeviceRecord {
                device_id: peer_meta_init.device_id.clone(),
                device_name: "Pixel-Test".to_owned(),
                platform: "Android".to_owned(),
                last_ip: "127.0.0.1".to_owned(),
                presence_port: peer_port,
                role: "peer".to_owned(),
                paired_at_unix_s: 100,
                last_seen_unix_s: 100,
            },
        )
        .unwrap();

        let mut loaded = load_paired_devices(&host_root);
        let st_online = probe_paired_devices(
            &host_meta.device_id,
            Some(&shared_key),
            &mut loaded,
            Duration::from_millis(250),
        );
        assert_eq!(st_online.len(), 1);
        assert!(st_online[0].online);
        assert!(st_online[0].rtt_ms.is_some());

        // Rotating key invalidates old key probes (SYNC-009 revocation)
        let next_key = rotate_key(&host_store).unwrap();
        let st_revoked = probe_paired_devices(
            &host_meta.device_id,
            Some(&next_key),
            &mut loaded,
            Duration::from_millis(120),
        );
        assert!(!st_revoked[0].online);
        assert_eq!(st_revoked[0].rtt_ms, None);

        // Removing selected peer deletes only that device record cleanly
        let (removed, remaining) =
            remove_paired_device(&host_root, &peer_meta_init.device_id).unwrap();
        assert_eq!(
            removed.as_ref().map(|d| d.device_id.as_str()),
            Some(peer_meta_init.device_id.as_str())
        );
        assert!(remaining.is_empty());
        assert!(load_paired_devices(&host_root).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires macOS Keychain"]
    fn two_keychain_accounts_pair() {
        use retrobox_platform::credentials::NativeCredentialStore;
        let invite = Invitation::bind(Ipv4Addr::LOCALHOST, 0).unwrap();
        let std::net::SocketAddr::V4(addr) = invite.listener.local_addr().unwrap() else {
            unreachable!()
        };
        let code = invite.code.clone();
        let service = format!("retrobox.test.{}", rand::random::<u64>());
        let a = NativeCredentialStore::new(&service, "a");
        let b = NativeCredentialStore::new(&service, "b");
        let host = a.clone();
        let worker = std::thread::spawn(move || invite.serve(&host));
        let joined = connect(addr, &code, &b);
        let served = worker.join().unwrap();
        let left = a.get(KEY).unwrap();
        let right = b.get(KEY).unwrap();
        a.delete(KEY).unwrap();
        b.delete(KEY).unwrap();
        joined.unwrap();
        served.unwrap();
        assert!(left.is_some() && left == right);
    }
}
