//! 可重入的 WebDAV 配对密钥迁移。待提交密钥只保存在系统凭据库。
use super::{SyncError, WebDavProvider};
use crate::pairing;
use retrobox_domain::{credentials::CredentialStore, save::hash_bytes};
use std::{collections::BTreeSet, io::Read, path::Path};

const PENDING: &str = "lan-v2-rotation-pending";
type Inventory = BTreeSet<(String, u32)>;

pub fn rotation_pending(store: &dyn CredentialStore) -> Result<bool, String> {
    store.get(PENDING).map(|v| v.is_some())
}

fn invalid_inventory() -> SyncError {
    SyncError::Network("WebDAV inventory incomplete".into())
}

fn parse_inventory(base: &str, xml: &str) -> Result<Inventory, SyncError> {
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        },
    )
    .map_err(|_| invalid_inventory())?;
    let root = doc.root_element();
    if !root.has_tag_name(("DAV:", "multistatus")) {
        return Err(invalid_inventory());
    }
    let base = reqwest::Url::parse(&format!("{base}/")).map_err(|_| invalid_inventory())?;
    let mut slots = Inventory::new();
    let mut found_collection = false;
    for node in root.children().filter(|n| n.is_element()) {
        if node.has_tag_name(("DAV:", "responsedescription")) {
            continue;
        }
        if !node.has_tag_name(("DAV:", "response")) {
            return Err(invalid_inventory());
        }
        let href = node
            .children()
            .find(|n| n.has_tag_name(("DAV:", "href")))
            .and_then(|n| n.text())
            .ok_or_else(invalid_inventory)?;
        let url = base.join(href.trim()).map_err(|_| invalid_inventory())?;
        if url.origin() != base.origin() || url.query().is_some() || url.fragment().is_some() {
            return Err(invalid_inventory());
        }
        let mut statuses = node
            .descendants()
            .filter(|n| n.has_tag_name(("DAV:", "status")))
            .peekable();
        if statuses.peek().is_none()
            || statuses.any(|s| s.text().and_then(|t| t.split_whitespace().nth(1)) != Some("200"))
        {
            return Err(invalid_inventory());
        }
        if url.path().trim_end_matches('/') == base.path().trim_end_matches('/') {
            found_collection = true;
            continue;
        }
        let name = url
            .path()
            .strip_prefix(base.path())
            .ok_or_else(invalid_inventory)?;
        if name.contains('%') {
            return Err(invalid_inventory());
        }
        let Some(stem) = name.strip_suffix(".sav") else {
            continue;
        };
        let Some((game, slot)) = stem.rsplit_once("_slot") else {
            continue;
        };
        let number = slot.parse::<u32>().map_err(|_| invalid_inventory())?;
        if game.is_empty()
            || !game
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            || number.to_string() != slot
        {
            return Err(invalid_inventory());
        }
        slots.insert((game.to_owned(), number));
    }
    if !found_collection {
        return Err(invalid_inventory());
    }
    Ok(slots)
}

impl WebDavProvider {
    fn inventory(&self) -> Result<Inventory, SyncError> {
        let method = reqwest::Method::from_bytes(b"PROPFIND").expect("PROPFIND");
        let response = self
            .auth_request(self.client.request(method, format!("{}/", self.base_url)))?
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(r#"<D:propfind xmlns:D="DAV:"><D:prop><D:resourcetype/></D:prop></D:propfind>"#)
            .send()
            .map_err(|_| invalid_inventory())?;
        if response.status().as_u16() != 207 {
            return Err(invalid_inventory());
        }
        const LIMIT: u64 = 8 * 1024 * 1024;
        let mut xml = String::new();
        response.take(LIMIT + 1).read_to_string(&mut xml)?;
        if xml.len() as u64 > LIMIT {
            return Err(invalid_inventory());
        }
        parse_inventory(&self.base_url, &xml)
    }

    /// 先盘点远端（包括本机不存在的槽位），失败后重试同一候选密钥。
    /// 必须读回并验证每个对象，Cloud PUT 成功但响应丢失也能继续。
    pub fn rotate_pairing_key(
        store: &dyn CredentialStore,
        root: &Path,
        url: &str,
        user: String,
        password: String,
    ) -> Result<usize, String> {
        let active = store.get(pairing::KEY)?.ok_or("缺少配对密钥")?;
        let old = Self::new(root, url, user.clone(), password.clone(), active.clone())
            .map_err(|_| "WebDAV 配置无效")?;
        let _lock = super::LocalFolderProvider::lock_dir(root).map_err(|_| "无法锁定同步目录")?;
        let scope = hash_bytes(format!("{}\n{}", old.base_url, user).as_bytes());
        let previous = hash_bytes(active.as_bytes());
        let pending = store.get(PENDING)?;
        let candidate = if let Some(record) = pending.as_deref() {
            let mut fields = record.splitn(3, ':');
            let (Some(account), Some(origin), Some(next)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err("轮换记录无效".into());
            };
            if scope != account || next.len() != 64 || !next.bytes().all(|c| c.is_ascii_hexdigit())
            {
                return Err("请恢复轮换前的 WebDAV 账户后重试".into());
            }
            if active == next {
                // 上次在提交后、清理记录前退出。
                store.delete(PENDING)?;
                return Ok(0);
            }
            if origin != previous {
                return Err("原配对密钥已变更".into());
            }
            next.to_owned()
        } else {
            pairing::new_key()
        };
        let slots = old
            .inventory()
            .map_err(|_| "无法完整列出云存档，请检查 WebDAV PROPFIND 权限后重试")?;
        let new = Self::new(root, url, user, password, candidate.clone())
            .map_err(|_| "WebDAV 配置无效")?;
        if store.get(pairing::KEY)?.as_deref() != Some(&active) {
            return Err("配对密钥已变更".into());
        }
        if pending.is_none() {
            store.set(PENDING, &format!("{scope}:{previous}:{candidate}"))?;
        }
        let retry = "云存档迁移未完成，已保留两把密钥。请再次点击轮换以继续";
        for (id, slot) in &slots {
            let expected = match old.read_remote_http(id, *slot) {
                Ok(Some(a)) if a.game_id == *id && a.slot == *slot && !a.bytes.is_empty() => {
                    let encoded = super::encode_artifact(&a);
                    let encrypted = new.encryption.encrypt(&encoded).map_err(|_| retry)?;
                    old.write_encrypted_remote_http(id, *slot, encrypted)
                        .map_err(|_| retry)?;
                    Some(hash_bytes(&encoded))
                }
                Err(SyncError::Crypto(_)) if pending.is_some() => None,
                _ => return Err(retry.into()),
            };
            let verified = new
                .read_remote_http(id, *slot)
                .map_err(|_| retry)?
                .ok_or(retry)?;
            if verified.game_id != *id
                || verified.slot != *slot
                || verified.bytes.is_empty()
                || expected
                    .is_some_and(|hash| hash != hash_bytes(&super::encode_artifact(&verified)))
            {
                return Err(retry.into());
            }
        }
        if old.inventory().map_err(|_| retry)? != slots
            || store.get(pairing::KEY)?.as_deref() != Some(&active)
        {
            return Err(retry.into());
        }
        store.set(pairing::KEY, &candidate)?;
        store.delete(PENDING)?;
        Ok(slots.len())
    }
}
