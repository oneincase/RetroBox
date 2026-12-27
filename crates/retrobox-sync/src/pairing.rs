use crate::crypto::EnvelopeKey;
use retrobox_domain::credentials::CredentialStore;
use rand::Rng;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    time::{Duration, Instant},
};

const PORT: u16 = 38471;
const TIMEOUT: Duration = Duration::from_secs(10);
pub const KEY: &str = "lan-v2";
type Result<T> = std::result::Result<T, &'static str>;

fn allowed(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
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
        loop {
            if self.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Err("cancelled");
            }
            if Instant::now() >= self.expires {
                return Err("expired");
            }
            match self.listener.accept() {
                Ok((mut stream, peer)) => {
                    if !matches!(peer.ip(),std::net::IpAddr::V4(ip) if allowed(ip)) {
                        continue;
                    }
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
                            let key = format!(
                                "{:032x}{:032x}",
                                rand::random::<u128>(),
                                rand::random::<u128>()
                            );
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
                    return if receive(&mut stream, &session)? == b"stored-v2" {
                        Ok(())
                    } else {
                        Err("invalid")
                    };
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
    let ip = address.trim().parse::<Ipv4Addr>().map_err(|_| "invalid")?;
    if !allowed(ip) {
        return Err("invalid");
    }
    connect(SocketAddrV4::new(ip, PORT), code, store)
}
fn connect(address: SocketAddrV4, code: &str, store: &dyn CredentialStore) -> Result<()> {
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
    send(&mut stream, &session, b"stored-v2")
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
    if n > 256 {
        return Err("invalid");
    }
    let mut frame = vec![0; n];
    stream.read_exact(&mut frame).map_err(|_| "invalid")?;
    key.decrypt(&frame).map_err(|_| "invalid")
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
