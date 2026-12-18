use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tauri::AppHandle;

use super::remote_ssh::{setup_remote_ssh_key_blocking, test_ssh_connection_blocking, SshTestResult};

const CONNECTIONS_FILE: &str = "connections.json";
const SECRETS_FILE: &str = "connection-secrets.json";
const HOST_KIND_LOCAL: &str = "local";
const HOST_KIND_SSH: &str = "ssh";

fn default_host_kind() -> String {
    HOST_KIND_SSH.to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SshCredential {
    pub id: String,
    pub name: String,
    pub username: String,
    pub private_key_path: String,
    pub has_password: bool,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SshCredentialInput {
    pub id: String,
    pub name: String,
    pub username: String,
    pub private_key_path: String,
    pub password: Option<String>,
    pub clear_password: bool,
}

fn default_ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ManagedHost {
    pub id: String,
    #[serde(default = "default_host_kind")]
    pub kind: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub credential_id: String,
    pub notes: String,
    pub updated_at: u64,
}

impl Default for ManagedHost {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: default_host_kind(),
            name: String::new(),
            address: String::new(),
            port: default_ssh_port(),
            credential_id: String::new(),
            notes: String::new(),
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ManagedHostInput {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub credential_id: String,
    pub notes: String,
}

impl ManagedHostInput {
    fn with_default_port(mut self) -> Self {
        if self.port == 0 {
            self.port = default_ssh_port();
        }
        self
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ConnectionsFile {
    credentials: Vec<SshCredential>,
    hosts: Vec<ManagedHost>,
    active_host_id: String,
    #[serde(default)]
    default_local_host_added: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInventory {
    pub credentials: Vec<SshCredential>,
    pub hosts: Vec<ManagedHost>,
    pub active_host_id: String,
}

type SecretStore = BTreeMap<String, String>;

fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    crate::core::config::app_config_dir(app)
}

fn connections_path(dir: &Path) -> PathBuf {
    dir.join(CONNECTIONS_FILE)
}

fn secrets_path(dir: &Path) -> PathBuf {
    dir.join(SECRETS_FILE)
}

fn load_store(dir: &Path) -> Result<ConnectionsFile, String> {
    let path = connections_path(dir);
    let mut store = crate::core::json_store::load::<ConnectionsFile>(&path, "连接配置")?
        .unwrap_or_default();

    let mut changed = false;
    for host in &mut store.hosts {
        if host.kind.trim().is_empty() {
            host.kind = default_host_kind();
            changed = true;
        }
    }
    if !store.default_local_host_added {
        if !store.hosts.iter().any(|host| host.kind == HOST_KIND_LOCAL) {
            let local = default_local_host(&store);
            store.hosts.insert(0, local);
        }
        store.default_local_host_added = true;
        changed = true;
    }

    if !store.active_host_id.is_empty()
        && !store
            .hosts
            .iter()
            .any(|host| host.id == store.active_host_id)
    {
        store.active_host_id.clear();
    }
    if store.active_host_id.is_empty() {
        if let Some(host) = store.hosts.first() {
            store.active_host_id = host.id.clone();
        }
    }
    if changed {
        store_connections(dir, &store)?;
    }
    Ok(store)
}

fn default_local_host(store: &ConnectionsFile) -> ManagedHost {
    let mut name = "本机".to_string();
    let mut sequence = 2;
    while store.hosts.iter().any(|host| same_name(&host.name, &name)) {
        name = format!("本机 {sequence}");
        sequence += 1;
    }
    ManagedHost {
        id: next_id("host", |candidate| {
            store.hosts.iter().any(|host| host.id == candidate)
        }),
        kind: HOST_KIND_LOCAL.to_string(),
        name,
        address: String::new(),
        port: default_ssh_port(),
        credential_id: String::new(),
        notes: String::new(),
        updated_at: now_millis(),
    }
}

fn store_connections(dir: &Path, store: &ConnectionsFile) -> Result<(), String> {
    crate::core::json_store::save(
        &connections_path(dir),
        store,
        "连接配置",
        crate::core::atomic_file::FilePermission::OwnerOnly,
    )
}

fn read_secrets(dir: &Path) -> Result<SecretStore, String> {
    let path = secrets_path(dir);
    Ok(crate::core::json_store::load::<SecretStore>(&path, "本地凭证")?.unwrap_or_default())
}

fn write_secrets(dir: &Path, secrets: &SecretStore) -> Result<(), String> {
    crate::core::json_store::save(
        &secrets_path(dir),
        secrets,
        "本地凭证",
        crate::core::atomic_file::FilePermission::OwnerOnly,
    )
}

fn inventory_at(dir: &Path) -> Result<ConnectionInventory, String> {
    let mut store = load_store(dir)?;
    let secrets = read_secrets(dir)?;
    for credential in &mut store.credentials {
        credential.has_password = secrets.contains_key(&credential.id);
    }
    Ok(ConnectionInventory {
        credentials: store.credentials,
        hosts: store.hosts,
        active_host_id: store.active_host_id,
    })
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

fn next_id(prefix: &str, used: impl Fn(&str) -> bool) -> String {
    let base = format!("{prefix}-{:x}", now_millis());
    if !used(&base) {
        return base;
    }
    let mut sequence = 1;
    loop {
        let candidate = format!("{base}-{sequence}");
        if !used(&candidate) {
            return candidate;
        }
        sequence += 1;
    }
}

fn same_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

fn save_credential_at(dir: &Path, input: SshCredentialInput) -> Result<SshCredential, String> {
    let name = input.name.trim().to_string();
    let username = input.username.trim().to_string();
    if name.is_empty() {
        return Err("请填写凭证名称".to_string());
    }
    if username.is_empty() {
        return Err("请填写登录用户名".to_string());
    }
    if username.starts_with('-') || username.chars().any(char::is_whitespace) {
        return Err("登录用户名不能包含空格或以 - 开头".to_string());
    }

    let mut store = load_store(dir)?;
    let requested_id = input.id.trim().to_string();
    let existing = if requested_id.is_empty() {
        None
    } else {
        store
            .credentials
            .iter()
            .position(|item| item.id == requested_id)
    };
    if store.credentials.iter().any(|item| {
        Some(item.id.as_str()) != existing.map(|index| store.credentials[index].id.as_str())
            && same_name(&item.name, &name)
    }) {
        return Err(format!("已存在名为「{name}」的凭证"));
    }

    let id = if requested_id.is_empty() {
        next_id("cred", |candidate| {
            store.credentials.iter().any(|item| item.id == candidate)
        })
    } else {
        requested_id
    };

    let mut secrets = read_secrets(dir)?;
    if input.clear_password {
        secrets.remove(&id);
    } else if let Some(password) = input.password.filter(|value| !value.is_empty()) {
        secrets.insert(id.clone(), password);
    }
    write_secrets(dir, &secrets)?;

    let record = SshCredential {
        id: id.clone(),
        name,
        username,
        private_key_path: input.private_key_path.trim().to_string(),
        has_password: secrets.contains_key(&id),
        updated_at: now_millis(),
    };
    match existing {
        Some(index) => store.credentials[index] = record.clone(),
        None => store.credentials.push(record.clone()),
    }
    store_connections(dir, &store)?;
    Ok(record)
}

fn delete_credential_at(dir: &Path, id: &str) -> Result<(), String> {
    let mut store = load_store(dir)?;
    let Some(credential) = store.credentials.iter().find(|item| item.id == id) else {
        return Err("凭证不存在或已被删除".to_string());
    };
    let names: Vec<&str> = store
        .hosts
        .iter()
        .filter(|host| host.credential_id == id)
        .map(|host| host.name.as_str())
        .collect();
    if !names.is_empty() {
        let mut listed = names.iter().take(3).copied().collect::<Vec<_>>().join("、");
        if names.len() > 3 {
            listed.push_str(" 等");
        }
        return Err(format!(
            "凭证「{}」仍关联主机 {}，请先为这些主机更换凭证。",
            credential.name, listed
        ));
    }

    store.credentials.retain(|item| item.id != id);
    store_connections(dir, &store)?;
    let mut secrets = read_secrets(dir)?;
    secrets.remove(id);
    write_secrets(dir, &secrets)
}

fn save_host_at(dir: &Path, input: ManagedHostInput) -> Result<ManagedHost, String> {
    let input = input.with_default_port();
    let kind = match input.kind.trim() {
        "" => HOST_KIND_SSH,
        HOST_KIND_LOCAL => HOST_KIND_LOCAL,
        HOST_KIND_SSH => HOST_KIND_SSH,
        _ => return Err("主机类型无效，请重新选择".to_string()),
    };
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("请填写主机名称".to_string());
    }

    let (address, port, credential_id) = if kind == HOST_KIND_LOCAL {
        (String::new(), default_ssh_port(), String::new())
    } else {
        let address = input.address.trim().to_string();
        if address.is_empty() {
            return Err("请填写主机地址".to_string());
        }
        if address.chars().any(char::is_whitespace) {
            return Err("主机地址不能包含空格".to_string());
        }
        if address.starts_with('-') {
            return Err("主机地址不能以 - 开头".to_string());
        }
        if input.port == 0 {
            return Err("SSH 端口需在 1 到 65535 之间".to_string());
        }
        (address, input.port, input.credential_id.trim().to_string())
    };

    let mut store = load_store(dir)?;
    if kind == HOST_KIND_SSH
        && !store
            .credentials
            .iter()
            .any(|credential| credential.id == credential_id)
    {
        return Err("所选凭证不存在，请重新选择".to_string());
    }

    let requested_id = input.id.trim().to_string();
    let existing = if requested_id.is_empty() {
        None
    } else {
        store.hosts.iter().position(|item| item.id == requested_id)
    };
    if store.hosts.iter().any(|item| {
        Some(item.id.as_str()) != existing.map(|index| store.hosts[index].id.as_str())
            && same_name(&item.name, &name)
    }) {
        return Err(format!("已存在名为「{name}」的主机"));
    }
    if kind == HOST_KIND_LOCAL
        && store.hosts.iter().any(|item| {
            item.kind == HOST_KIND_LOCAL
                && Some(item.id.as_str()) != existing.map(|index| store.hosts[index].id.as_str())
        })
    {
        return Err("本机主机已存在，请直接编辑现有主机".to_string());
    }

    let id = if requested_id.is_empty() {
        next_id("host", |candidate| {
            store.hosts.iter().any(|item| item.id == candidate)
        })
    } else {
        requested_id
    };

    let record = ManagedHost {
        id: id.clone(),
        kind: kind.to_string(),
        name,
        address,
        port,
        credential_id,
        notes: input.notes.trim().to_string(),
        updated_at: now_millis(),
    };
    match existing {
        Some(index) => store.hosts[index] = record.clone(),
        None => store.hosts.push(record.clone()),
    }
    if store.active_host_id.is_empty() {
        store.active_host_id = id;
    }
    store_connections(dir, &store)?;
    Ok(record)
}

fn delete_host_at(dir: &Path, id: &str) -> Result<ConnectionInventory, String> {
    let mut store = load_store(dir)?;
    let before = store.hosts.len();
    store.hosts.retain(|host| host.id != id);
    if store.hosts.len() == before {
        return Err("主机不存在或已被删除".to_string());
    }
    if store.active_host_id == id {
        store.active_host_id = store
            .hosts
            .first()
            .map(|host| host.id.clone())
            .unwrap_or_default();
    }
    store_connections(dir, &store)?;
    inventory_at(dir)
}

fn set_active_host_at(dir: &Path, id: &str) -> Result<ConnectionInventory, String> {
    let mut store = load_store(dir)?;
    if !store.hosts.iter().any(|host| host.id == id) {
        return Err("主机不存在或已被删除".to_string());
    }
    store.active_host_id = id.to_string();
    store_connections(dir, &store)?;
    inventory_at(dir)
}

#[derive(Debug, Clone)]
pub(crate) enum ResolvedHostTarget {
    Local,
    Remote {
        host: String,
        port: u16,
        user: String,
        key_path: Option<String>,
    },
}

pub(crate) fn resolve_host_target(
    app: &AppHandle,
    host_id: &str,
) -> Result<ResolvedHostTarget, String> {
    let dir = config_dir(app)?;
    let store = load_store(&dir)?;
    let host = store
        .hosts
        .iter()
        .find(|item| item.id == host_id)
        .cloned()
        .ok_or_else(|| "主机不存在或已被删除".to_string())?;
    if host.kind == HOST_KIND_LOCAL {
        return Ok(ResolvedHostTarget::Local);
    }
    let credential = store
        .credentials
        .iter()
        .find(|item| item.id == host.credential_id)
        .cloned()
        .ok_or_else(|| "主机关联的凭证不存在，请编辑主机后重新选择".to_string())?;
    let key_path = if credential.private_key_path.trim().is_empty() {
        None
    } else {
        Some(credential.private_key_path)
    };
    Ok(ResolvedHostTarget::Remote {
        host: host.address,
        port: host.port,
        user: credential.username,
        key_path,
    })
}

fn host_connection_at(dir: &Path, id: &str) -> Result<(ManagedHost, SshCredential), String> {
    let store = load_store(dir)?;
    let host = store
        .hosts
        .iter()
        .find(|host| host.id == id)
        .cloned()
        .ok_or_else(|| "主机不存在或已被删除".to_string())?;
    if host.kind == HOST_KIND_LOCAL {
        return Err("本机主机无需配置 SSH 连接".to_string());
    }
    let credential = store
        .credentials
        .iter()
        .find(|credential| credential.id == host.credential_id)
        .cloned()
        .ok_or_else(|| "主机关联的凭证不存在，请编辑主机后重新选择".to_string())?;
    Ok((host, credential))
}

#[tauri::command]
pub fn list_connection_inventory(app: AppHandle) -> Result<ConnectionInventory, String> {
    inventory_at(&config_dir(&app)?)
}

#[tauri::command]
pub fn save_ssh_credential(
    app: AppHandle,
    credential: SshCredentialInput,
) -> Result<SshCredential, String> {
    save_credential_at(&config_dir(&app)?, credential)
}

#[tauri::command]
pub fn delete_ssh_credential(app: AppHandle, id: String) -> Result<(), String> {
    delete_credential_at(&config_dir(&app)?, &id)
}

#[tauri::command]
pub fn save_managed_host(app: AppHandle, host: ManagedHostInput) -> Result<ManagedHost, String> {
    save_host_at(&config_dir(&app)?, host)
}

#[tauri::command]
pub fn delete_managed_host(app: AppHandle, id: String) -> Result<ConnectionInventory, String> {
    delete_host_at(&config_dir(&app)?, &id)
}

#[tauri::command]
pub fn set_active_managed_host(app: AppHandle, id: String) -> Result<ConnectionInventory, String> {
    set_active_host_at(&config_dir(&app)?, &id)
}

#[tauri::command]
pub async fn test_managed_host_connection(
    app: AppHandle,
    id: String,
) -> Result<SshTestResult, String> {
    crate::commands::blocking::run(move || test_managed_host_connection_blocking(app, id)).await
}

pub(crate) fn test_managed_host_connection_blocking(app: AppHandle, id: String) -> Result<SshTestResult, String> {
    let dir = config_dir(&app)?;
    let (host, credential) = host_connection_at(&dir, &id)?;
    let key_result = test_ssh_connection_blocking(
        host.address.clone(),
        host.port,
        credential.username.clone(),
        if credential.private_key_path.is_empty() {
            None
        } else {
            Some(credential.private_key_path)
        },
    );
    if key_result.as_ref().map(|result| result.success).unwrap_or(false) {
        return key_result;
    }
    let password = read_secrets(&dir)?.remove(&credential.id);
    if let Some(password) = password.filter(|value| !value.is_empty()) {
        return crate::commands::remote_ssh::test_ssh_connection_with_password_blocking(
            host.address,
            host.port,
            credential.username,
            &password,
        );
    }
    key_result
}

#[tauri::command]
pub async fn setup_managed_host_access(
    app: AppHandle,
    id: String,
    password: Option<String>,
) -> Result<SshTestResult, String> {
    crate::commands::blocking::run(move || setup_managed_host_access_blocking(app, id, password)).await
}

pub(crate) fn saved_password_for_remote(
    app: &AppHandle,
    address: &str,
    port: u16,
    username: &str,
) -> Option<String> {
    let dir = config_dir(app).ok()?;
    let store = load_store(&dir).ok()?;
    let mut secrets = read_secrets(&dir).ok()?;
    for host in &store.hosts {
        if host.kind != HOST_KIND_SSH
            || host.address.trim() != address.trim()
            || host.port != port
        {
            continue;
        }
        if let Some(cred) = store
            .credentials
            .iter()
            .find(|c| c.id == host.credential_id && c.username.trim() == username.trim())
        {
            if let Some(pwd) = secrets.remove(&cred.id).filter(|v| !v.is_empty()) {
                return Some(pwd);
            }
        }
    }
    None
}

pub(crate) fn setup_managed_host_access_blocking(
    app: AppHandle,
    id: String,
    override_password: Option<String>,
) -> Result<SshTestResult, String> {
    let dir = config_dir(&app)?;
    let (host, credential) = host_connection_at(&dir, &id)?;
    let password = override_password
        .filter(|value| !value.is_empty())
        .or_else(|| read_secrets(&dir).ok().and_then(|mut s| s.remove(&credential.id)));
    setup_remote_ssh_key_blocking(
        host.address,
        host.port,
        credential.username,
        password,
        if credential.private_key_path.is_empty() {
            None
        } else {
            Some(credential.private_key_path)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "deploy-desktop-connections-{label}-{}-{}",
            std::process::id(),
            now_millis()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn corrupt_store_is_reported_and_backed_up() {
        let dir = temp_dir("corrupt-store");
        fs::write(dir.join(CONNECTIONS_FILE), "{\"hosts\": [").unwrap();

        let error = load_store(&dir).unwrap_err();
        assert!(error.contains("连接配置已损坏"), "unexpected message: {error}");
        assert!(!dir.join(CONNECTIONS_FILE).exists());
        let backup_exists = fs::read_dir(&dir).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".corrupt-")
        });
        assert!(backup_exists, "损坏的连接配置应保留备份");

        let _ = fs::remove_dir_all(&dir);
    }

    fn credential(name: &str) -> SshCredentialInput {
        SshCredentialInput {
            name: name.to_string(),
            username: "root".to_string(),
            private_key_path: "/tmp/id_ed25519_deploy".to_string(),
            password: None,
            ..SshCredentialInput::default()
        }
    }

    fn host(name: &str, credential_id: &str) -> ManagedHostInput {
        ManagedHostInput {
            kind: HOST_KIND_SSH.to_string(),
            name: name.to_string(),
            address: "192.0.2.10".to_string(),
            port: 22,
            credential_id: credential_id.to_string(),
            ..ManagedHostInput::default()
        }
    }

    fn local_host(name: &str) -> ManagedHostInput {
        ManagedHostInput {
            kind: HOST_KIND_LOCAL.to_string(),
            name: name.to_string(),
            ..ManagedHostInput::default()
        }
    }

    #[test]
    fn password_is_stored_separately_and_not_returned() {
        let dir = temp_dir("secrets");
        let mut input = credential("生产环境");
        input.password = Some("secret-password".to_string());
        let saved = save_credential_at(&dir, input).unwrap();

        assert!(saved.has_password);
        let connections = fs::read_to_string(connections_path(&dir)).unwrap();
        assert!(!connections.contains("secret-password"));
        let secrets = read_secrets(&dir).unwrap();
        assert_eq!(
            secrets.get(&saved.id).map(String::as_str),
            Some("secret-password")
        );

        let inventory = inventory_at(&dir).unwrap();
        assert!(inventory.credentials[0].has_password);
        assert!(!serde_json::to_string(&inventory)
            .unwrap()
            .contains("secret-password"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(secrets_path(&dir))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn host_lifecycle_keeps_one_active_host() {
        let dir = temp_dir("hosts");
        let saved_credential = save_credential_at(&dir, credential("运维账号")).unwrap();
        let first = save_host_at(&dir, host("生产主机", &saved_credential.id)).unwrap();
        let second = save_host_at(&dir, host("备用主机", &saved_credential.id)).unwrap();

        let inventory = inventory_at(&dir).unwrap();
        let local = inventory
            .hosts
            .iter()
            .find(|host| host.kind == HOST_KIND_LOCAL)
            .cloned()
            .expect("默认本机主机");
        assert_eq!(inventory.active_host_id, local.id);

        let inventory = set_active_host_at(&dir, &second.id).unwrap();
        assert_eq!(inventory.active_host_id, second.id);

        let inventory = delete_host_at(&dir, &second.id).unwrap();
        assert_eq!(inventory.active_host_id, local.id);

        set_active_host_at(&dir, &first.id).unwrap();

        let error = delete_credential_at(&dir, &saved_credential.id).unwrap_err();
        assert!(error.contains("仍关联主机"));

        let inventory = delete_host_at(&dir, &first.id).unwrap();
        assert_eq!(inventory.active_host_id, local.id);
        delete_host_at(&dir, &local.id).unwrap();
        delete_credential_at(&dir, &saved_credential.id).unwrap();
        let inventory = inventory_at(&dir).unwrap();
        assert!(inventory.credentials.is_empty());
        assert!(inventory.hosts.is_empty());
        assert!(inventory.active_host_id.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seeds_a_local_host_only_once() {
        let dir = temp_dir("default-local");
        let inventory = inventory_at(&dir).unwrap();
        assert_eq!(inventory.hosts.len(), 1);
        let local = &inventory.hosts[0];
        assert_eq!(local.kind, HOST_KIND_LOCAL);
        assert_eq!(local.name, "本机");
        assert_eq!(inventory.active_host_id, local.id);

        let inventory = delete_host_at(&dir, &local.id).unwrap();
        assert!(inventory.hosts.is_empty());
        assert!(inventory.active_host_id.is_empty());

        let inventory = inventory_at(&dir).unwrap();
        assert!(inventory.hosts.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn local_host_needs_no_credentials_and_is_unique() {
        let dir = temp_dir("local-host");
        let inventory = inventory_at(&dir).unwrap();
        delete_host_at(&dir, &inventory.hosts[0].id).unwrap();

        let saved = save_host_at(
            &dir,
            ManagedHostInput {
                kind: HOST_KIND_LOCAL.to_string(),
                name: "现场本机".to_string(),
                address: "ignored.example.com".to_string(),
                port: 2222,
                credential_id: "missing-credential".to_string(),
                ..ManagedHostInput::default()
            },
        )
        .unwrap();
        assert_eq!(saved.kind, HOST_KIND_LOCAL);
        assert!(saved.address.is_empty());
        assert_eq!(saved.port, 22);
        assert!(saved.credential_id.is_empty());

        let error = save_host_at(&dir, local_host("另一台本机")).unwrap_err();
        assert!(error.contains("本机"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn existing_configuration_gets_a_local_host_without_losing_active_host() {
        let dir = temp_dir("local-migration");
        let mut store = ConnectionsFile::default();
        store.credentials.push(SshCredential {
            id: "cred-remote".to_string(),
            name: "远程账号".to_string(),
            username: "root".to_string(),
            private_key_path: String::new(),
            has_password: false,
            updated_at: 1,
        });
        store.hosts.push(ManagedHost {
            id: "host-remote".to_string(),
            kind: HOST_KIND_SSH.to_string(),
            name: "远程主机".to_string(),
            address: "192.0.2.20".to_string(),
            port: 22,
            credential_id: "cred-remote".to_string(),
            notes: String::new(),
            updated_at: 1,
        });
        store.active_host_id = "host-remote".to_string();
        store_connections(&dir, &store).unwrap();

        let inventory = inventory_at(&dir).unwrap();
        assert_eq!(inventory.active_host_id, "host-remote");
        assert!(inventory
            .hosts
            .iter()
            .any(|host| host.kind == HOST_KIND_LOCAL));
        assert!(inventory
            .hosts
            .iter()
            .any(|host| host.id == "host-remote" && host.kind == HOST_KIND_SSH));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_option_like_credentials_and_addresses() {
        let dir = temp_dir("validation");
        let mut unsafe_credential = credential("异常账号");
        unsafe_credential.username = "-oProxyCommand=whoami".to_string();
        let error = save_credential_at(&dir, unsafe_credential).unwrap_err();
        assert!(error.contains("登录用户名"));

        let saved_credential = save_credential_at(&dir, credential("运维账号")).unwrap();
        let mut unsafe_host = host("异常主机", &saved_credential.id);
        unsafe_host.address = "-oProxyCommand=whoami".to_string();
        let error = save_host_at(&dir, unsafe_host).unwrap_err();
        assert!(error.contains("主机地址"));

        fs::remove_dir_all(dir).unwrap();
    }
}
