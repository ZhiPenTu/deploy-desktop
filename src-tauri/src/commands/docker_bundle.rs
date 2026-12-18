//! Docker + Compose 一体离线包的下载、校验与上传。
//!
//! 用户只需在界面选择一个架构，应用负责下载 Docker 官方静态二进制包和对应的
//! Compose 单文件，并在本地组装成可直接安装的目录或压缩包。下载地址只按固定的
//! 官方来源拼装，不接受前端传入任意 URL。

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::ipc::Channel;

use crate::core::process::InputProgress;

/// Docker 静态二进制与 Compose 的固定版本。国产系统普遍停留在较老内核，
/// 固定版本比"永远取最新"更容易在麒麟、统信、openEuler 上复现和验证。
pub(crate) const ENGINE_VERSION: &str = "24.0.9";
pub(crate) const COMPOSE_VERSION: &str = "v2.24.7";

const ENGINE_MIRRORS: &[&str] = &[
    "https://download.docker.com/linux/static/stable",
    "https://mirrors.aliyun.com/docker-ce/linux/static/stable",
    "https://mirrors.tuna.tsinghua.edu.cn/docker-ce/linux/static/stable",
    "https://repo.huaweicloud.com/docker-ce/linux/static/stable",
];

const COMPOSE_MIRRORS: &[&str] = &[
    "https://github.com/docker/compose/releases/download",
    "https://ghfast.top/https://github.com/docker/compose/releases/download",
];

const MAX_PART_BYTES: u64 = 1_500 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DockerBundleArch {
    pub arch: String,
    pub label: String,
    /// Docker Engine 静态二进制版本。
    pub version: String,
    pub compose_version: String,
    pub engine_file: String,
    pub compose_file: String,
    /// 本机默认缓存中是否已有完整离线包。
    pub downloaded: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerBundleCatalog {
    pub architectures: Vec<DockerBundleArch>,
    pub default_arch: String,
    pub default_version: String,
    pub download_dir: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerBundleProgress {
    pub stage: String,
    pub part: String,
    pub downloaded: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerBundleResult {
    pub arch: String,
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub engine_sha256: String,
    pub compose_sha256: String,
}

#[tauri::command]
pub async fn list_docker_bundle_architectures(
    app: tauri::AppHandle,
    online: Option<bool>,
) -> Result<DockerBundleCatalog, String> {
    crate::commands::blocking::run(move || {
        list_docker_bundle_architectures_blocking(&app, online.unwrap_or(false))
    })
    .await
}

#[tauri::command]
pub async fn download_docker_bundle(
    arch: String,
    version: String,
    save_path: String,
    on_event: Channel<DockerBundleProgress>,
) -> Result<DockerBundleResult, String> {
    crate::commands::blocking::run(move || {
        download_docker_bundle_blocking(arch, version, save_path, &|progress| {
            let _ = on_event.send(progress.clone());
        })
    })
    .await
}

#[tauri::command]
pub async fn upload_docker_bundle(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    local_path: String,
    remote_dir: String,
) -> Result<String, String> {
    crate::commands::blocking::run(move || {
        upload_docker_bundle_blocking(host, port, user, key_path, local_path, remote_dir)
    })
    .await
}

/// 下载进度回调。命令入口用 Channel，其他调用方（自动安装）直接传闭包。
pub(crate) type BundleProgressSink<'a> = &'a (dyn Fn(&DockerBundleProgress) + Send + Sync);

const MAX_LISTED_VERSIONS: usize = 12;

const SUPPORTED_ARCHES: [(&str, &str); 2] = [
    ("x86_64", "AMD64（x86_64）"),
    ("aarch64", "ARM64（aarch64）"),
];

fn arch_entries(bundle_dir: &Path, online: bool) -> (Vec<DockerBundleArch>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut entries = Vec::new();
    for (arch, label) in SUPPORTED_ARCHES {
        for version in available_versions(bundle_dir, arch, online, &mut warnings) {
            entries.push(bundle_entry(bundle_dir, arch, label, &version));
        }
    }
    (entries, warnings)
}

pub(crate) fn compose_version_plain() -> &'static str {
    COMPOSE_VERSION.trim_start_matches('v')
}

pub(crate) fn bundle_file_name(arch: &str, version: &str) -> String {
    format!(
        "docker-bundle-{arch}-{version}-compose-{}.tgz",
        compose_version_plain()
    )
}

/// 解析离线包文件名，兼容新版 `docker-bundle-<arch>-<engine>-compose-<compose>.tgz`
/// 与旧版 `docker-bundle-<arch>-<engine>.tgz`（支持 `.tar.gz` 及大小写后缀）。
pub(crate) fn parse_bundle_file_name(file_name: &str) -> Option<(String, String, Option<String>)> {
    let lower = file_name.to_ascii_lowercase();
    let suffix_len = if lower.ends_with(".tar.gz") {
        ".tar.gz".len()
    } else if lower.ends_with(".tgz") {
        ".tgz".len()
    } else {
        return None;
    };
    let without_ext = &file_name[..file_name.len().saturating_sub(suffix_len)];
    let rest = without_ext.strip_prefix("docker-bundle-")?;
    let (arch, ver_part) = rest.split_once('-')?;
    if arch.is_empty() || ver_part.is_empty() {
        return None;
    }
    if let Some((engine_ver, compose_ver)) = ver_part.split_once("-compose-") {
        if !engine_ver.is_empty() && !compose_ver.is_empty() {
            return Some((
                arch.to_string(),
                engine_ver.to_string(),
                Some(compose_ver.trim_start_matches('v').to_string()),
            ));
        }
    }
    Some((arch.to_string(), ver_part.to_string(), None))
}

/// 在目录中查找已完整下载的对应架构与版本的离线包（优先新命名，兼容旧命名与不同 Compose 版本）。
pub(crate) fn find_existing_bundle_path(
    bundle_dir: &Path,
    arch: &str,
    version: &str,
) -> Option<PathBuf> {
    let preferred = bundle_dir.join(bundle_file_name(arch, version));
    if bundle_archive_is_complete(&preferred) {
        return Some(preferred);
    }
    let legacy = bundle_dir.join(format!("docker-bundle-{arch}-{version}.tgz"));
    if bundle_archive_is_complete(&legacy) {
        return Some(legacy);
    }
    let entries = fs::read_dir(bundle_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some((parsed_arch, parsed_version, _)) = parse_bundle_file_name(&name) {
            if parsed_arch == arch && parsed_version == version && bundle_archive_is_complete(&path)
            {
                return Some(path);
            }
        }
    }
    None
}

fn bundle_entry(bundle_dir: &Path, arch: &str, label: &str, version: &str) -> DockerBundleArch {
    let cached = find_existing_bundle_path(bundle_dir, arch, version);
    let compose_version = cached
        .as_deref()
        .and_then(|path| path.file_name().and_then(|name| name.to_str()))
        .and_then(parse_bundle_file_name)
        .and_then(|(_, _, cv)| cv)
        .unwrap_or_else(|| compose_version_plain().to_string());
    DockerBundleArch {
        arch: arch.to_string(),
        label: label.to_string(),
        version: version.to_string(),
        compose_version,
        engine_file: format!("docker-{version}.tgz"),
        compose_file: "docker-compose".to_string(),
        size_bytes: cached
            .as_deref()
            .and_then(|path| fs::metadata(path).ok())
            .map(|meta| meta.len())
            .unwrap_or(0),
        downloaded: cached.is_some(),
    }
}

/// 在线版本列表 + 本机已下载版本；离线时只显示已下载与默认版本。
fn available_versions(
    bundle_dir: &Path,
    arch: &str,
    online: bool,
    warnings: &mut Vec<String>,
) -> Vec<String> {
    let mut versions: Vec<String> = Vec::new();
    if online {
        match linux_index_versions(arch) {
            Ok(list) => versions.extend(list),
            Err(error) => {
                log::warn!(target: "docker-bundle", "获取 {arch} 在线版本失败：{error}");
                warnings.push(format!(
                    "未能获取 Linux（{arch}）在线版本列表，仅显示本机已下载版本"
                ));
            }
        }
    }
    versions.extend(cached_versions(bundle_dir, arch));
    versions.push(ENGINE_VERSION.to_string());
    versions.sort_by(|left, right| compare_versions(right, left));
    versions.dedup();
    versions.truncate(MAX_LISTED_VERSIONS);
    // 默认版本始终出现在列表里，避免被更新的在线版本挤出。
    if !versions.iter().any(|version| version == ENGINE_VERSION) {
        versions.pop();
        versions.push(ENGINE_VERSION.to_string());
    }
    versions
}

fn linux_index_versions(arch: &str) -> Result<Vec<String>, String> {
    let html = super::docker_download::fetch_text(&format!("{}/{arch}/", ENGINE_MIRRORS[0]))?;
    Ok(super::docker_download::parse_linux_index(&html, arch)
        .into_iter()
        .map(|package| package.version)
        .filter(|version| is_valid_version(version))
        .collect())
}

fn cached_versions(bundle_dir: &Path, arch: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(bundle_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let (parsed_arch, version, _) = parse_bundle_file_name(&name)?;
            (parsed_arch == arch && is_valid_version(&version)).then_some(version)
        })
        .collect()
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    super::docker_download::compare_versions(left, right)
}

fn is_valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 32
        && version.split('.').count() >= 2
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
}

/// 旧版系统缓存目录，用于平滑迁移已下载的 Docker 离线包。
pub(crate) fn bundle_cache_dir() -> Result<PathBuf, String> {
    let base = dirs::cache_dir()
        .or_else(dirs::data_dir)
        .or_else(dirs::home_dir)
        .ok_or_else(|| "无法确定离线包缓存目录".to_string())?;
    Ok(base.join("deploy-desktop").join("docker-bundles"))
}

#[cfg(test)]
pub(crate) fn bundle_cache_path(arch: &str, version: &str) -> Result<PathBuf, String> {
    Ok(bundle_cache_dir()?.join(bundle_file_name(arch, version)))
}

/// 与离线镜像包统一存放的 Docker 环境离线包目录，并自动迁移旧缓存目录中的完整文件。
pub(crate) fn bundle_cache_dir_for_app(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let target = super::image_library::effective_docker_bundle_dir(app);
    migrate_legacy_bundles(&target);
    Ok(target)
}

pub(crate) fn bundle_cache_path_for_app(
    app: &tauri::AppHandle,
    arch: &str,
    version: &str,
) -> Result<PathBuf, String> {
    Ok(bundle_cache_dir_for_app(app)?.join(bundle_file_name(arch, version)))
}

fn migrate_legacy_bundles(target_dir: &Path) {
    use std::sync::{Mutex, OnceLock};
    static MIGRATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = MIGRATE_LOCK.get_or_init(|| Mutex::new(())).lock();

    let Ok(legacy_dir) = bundle_cache_dir() else {
        return;
    };
    if legacy_dir == target_dir || target_dir.starts_with(&legacy_dir) || !legacy_dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(&legacy_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let source = entry.path();
        let is_plain_file = fs::symlink_metadata(&source)
            .map(|meta| meta.is_file() && !meta.file_type().is_symlink())
            .unwrap_or(false);
        if !is_plain_file {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.starts_with("docker-bundle-") && name.ends_with(".tgz")) {
            continue;
        }
        if !bundle_archive_is_complete(&source) {
            continue;
        }
        let dest = target_dir.join(&name);
        if dest.exists() {
            continue;
        }
        if fs::create_dir_all(target_dir).is_err() {
            return;
        }
        if fs::rename(&source, &dest).is_err() {
            let staging = target_dir.join(format!(".migrating-{}-{}", name, std::process::id()));
            let _ = fs::remove_file(&staging);
            if fs::copy(&source, &staging).is_ok() && fs::rename(&staging, &dest).is_ok() {
                let _ = fs::remove_file(&source);
            } else {
                let _ = fs::remove_file(&staging);
            }
        }
    }
}

fn list_docker_bundle_architectures_blocking(
    app: &tauri::AppHandle,
    online: bool,
) -> Result<DockerBundleCatalog, String> {
    let default_arch = if std::env::consts::ARCH == "aarch64" {
        "aarch64"
    } else {
        "x86_64"
    };
    let bundle_dir = bundle_cache_dir_for_app(app)?;
    let (architectures, warnings) = arch_entries(&bundle_dir, online);
    if architectures.is_empty() {
        return Err("未能获取可用的 Docker 离线包版本列表，请检查网络后重试".to_string());
    }
    Ok(DockerBundleCatalog {
        architectures,
        default_arch: default_arch.to_string(),
        default_version: ENGINE_VERSION.to_string(),
        download_dir: bundle_dir.display().to_string(),
        warnings,
    })
}

fn is_supported_arch(arch: &str) -> bool {
    matches!(arch, "x86_64" | "aarch64")
}

fn engine_urls(arch: &str, version: &str) -> Vec<String> {
    ENGINE_MIRRORS
        .iter()
        .map(|base| format!("{base}/{arch}/docker-{version}.tgz"))
        .collect()
}

fn compose_urls(arch: &str) -> Vec<String> {
    COMPOSE_MIRRORS
        .iter()
        .map(|base| format!("{base}/{COMPOSE_VERSION}/docker-compose-linux-{arch}"))
        .collect()
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .user_agent(concat!("deploy-desktop/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| {
            log::error!(target: "docker-bundle", "创建下载客户端失败：{error}");
            "无法创建下载连接，请稍后重试".to_string()
        })
}

/// 按镜像顺序尝试下载单个文件；前一个来源失败或校验不符时自动切换下一个。
fn fetch_part(
    urls: &[String],
    target: &Path,
    part: &str,
    on_event: BundleProgressSink<'_>,
) -> Result<(u64, String), String> {
    let mut last_error = String::new();
    for url in urls {
        match download_one(url, target, part, on_event) {
            Ok(result) => return Ok(result),
            Err(error) => {
                log::warn!(target: "docker-bundle", "下载来源失败：{}：{error}", crate::logging::safe_url(url));
                last_error = error;
                let _ = fs::remove_file(target);
            }
        }
    }
    Err(if last_error.is_empty() {
        "没有可用的下载来源".to_string()
    } else {
        last_error
    })
}

fn download_one(
    url: &str,
    target: &Path,
    part: &str,
    on_event: BundleProgressSink<'_>,
) -> Result<(u64, String), String> {
    let client = client(Duration::from_secs(3600))?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|error| format!("连接下载地址失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("下载地址返回 HTTP {}", response.status()));
    }
    let total = response.content_length().unwrap_or(0);
    if total > MAX_PART_BYTES {
        return Err("下载文件超过大小上限，已停止".to_string());
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(target)
        .map_err(|error| format!("无法写入临时文件：{error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut downloaded = 0u64;
    on_event(&DockerBundleProgress {
        stage: "download".to_string(),
        part: part.to_string(),
        downloaded: 0,
        total,
    });
    loop {
        let read = response
            .read(&mut buffer)
            .map_err(|error| format!("下载中断：{error}"))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|error| format!("写入失败：{error}"))?;
        hasher.update(&buffer[..read]);
        downloaded += read as u64;
        if downloaded > MAX_PART_BYTES {
            return Err("下载文件超过大小上限，已停止".to_string());
        }
        on_event(&DockerBundleProgress {
            stage: "download".to_string(),
            part: part.to_string(),
            downloaded,
            total,
        });
    }
    output
        .flush()
        .map_err(|error| format!("写入失败：{error}"))?;
    output
        .sync_all()
        .map_err(|error| format!("写入失败：{error}"))?;
    drop(output);
    if downloaded == 0 {
        return Err("下载内容为空".to_string());
    }
    if total > 0 && downloaded != total {
        return Err("下载内容不完整".to_string());
    }
    Ok((downloaded, hex(&hasher.finalize())))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 校验两个文件确实是 Linux 对应架构的 ELF，避免把错误架构的包发到目标机。
fn validate_elf(path: &Path, arch: &str) -> Result<(), String> {
    let mut file = fs::File::open(path).map_err(|error| format!("无法读取文件：{error}"))?;
    let mut header = [0u8; 20];
    file.read_exact(&mut header)
        .map_err(|_| "文件过小，不是有效的二进制".to_string())?;
    if &header[0..4] != b"\x7fELF" {
        return Err("文件不是 Linux 可执行程序".to_string());
    }
    let machine = u16::from_le_bytes([header[18], header[19]]);
    let expected = if arch == "aarch64" { 183 } else { 62 };
    if machine != expected {
        return Err(format!(
            "文件架构与所选 {arch} 不一致（ELF machine={machine}）"
        ));
    }
    Ok(())
}

/// 解出 Docker tgz 里的文件清单，确认至少包含 dockerd 与 docker。
fn validate_engine_tarball(path: &Path) -> Result<(), String> {
    let file = fs::File::open(path).map_err(|error| format!("无法读取 Docker 安装包：{error}"))?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let mut has_dockerd = false;
    let mut has_docker = false;
    for entry in archive
        .entries()
        .map_err(|error| format!("Docker 安装包无法解包：{error}"))?
    {
        let entry = entry.map_err(|error| format!("Docker 安装包内容异常：{error}"))?;
        let name = entry
            .path()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default();
        let base = name.rsplit('/').next().unwrap_or("");
        has_dockerd |= base == "dockerd";
        has_docker |= base == "docker";
    }
    if !has_dockerd || !has_docker {
        return Err("Docker 安装包缺少 dockerd 或 docker".to_string());
    }
    Ok(())
}

fn resolve_target(save_path: &str) -> Result<PathBuf, String> {
    let raw = save_path.trim();
    if raw.is_empty() {
        return Err("请选择离线包的保存位置".to_string());
    }
    let selected = PathBuf::from(raw);
    if !selected.is_absolute() {
        return Err("请选择完整的保存位置".to_string());
    }
    Ok(selected)
}

pub(crate) fn download_docker_bundle_blocking(
    arch: String,
    version: String,
    save_path: String,
    on_event: BundleProgressSink<'_>,
) -> Result<DockerBundleResult, String> {
    if !is_supported_arch(&arch) {
        return Err("所选架构无效，请重新选择".to_string());
    }
    if !is_valid_version(&version) {
        return Err("所选 Docker 版本无效，请重新选择".to_string());
    }
    let target = resolve_target(&save_path)?;
    let parent = target
        .parent()
        .ok_or_else(|| "所选保存位置无效，请重新选择".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("无法创建保存目录：{error}"))?;

    let suffix = crate::core::backup::unique_suffix();
    let staging = parent.join(format!(".docker-bundle-{arch}-{version}-{suffix}"));
    fs::create_dir_all(&staging).map_err(|error| format!("无法创建临时目录：{error}"))?;

    let result = (|| -> Result<DockerBundleResult, String> {
        let engine_path = staging.join(format!("docker-{version}.tgz"));
        let compose_path = staging.join("docker-compose");

        log::info!(
            target: "docker-bundle",
            "开始准备 Docker 离线包：架构={arch} 版本={version}"
        );
        let (engine_size, engine_sha) = fetch_part(
            &engine_urls(&arch, &version),
            &engine_path,
            "engine",
            on_event,
        )?;
        validate_engine_tarball(&engine_path)?;
        let (compose_size, compose_sha) =
            fetch_part(&compose_urls(&arch), &compose_path, "compose", on_event)?;
        validate_elf(&compose_path, &arch)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&compose_path, fs::Permissions::from_mode(0o755))
                .map_err(|error| format!("无法设置 Compose 执行权限：{error}"))?;
        }

        let manifest = format!(
            "{{\n  \"arch\": \"{arch}\",\n  \"engineVersion\": \"{version}\",\n  \"composeVersion\": \"{}\",\n  \"engineFile\": \"docker-{version}.tgz\",\n  \"engineSha256\": \"{engine_sha}\",\n  \"composeFile\": \"docker-compose\",\n  \"composeSha256\": \"{compose_sha}\"\n}}\n",
            COMPOSE_VERSION.trim_start_matches('v')
        );
        fs::write(staging.join("manifest.json"), manifest)
            .map_err(|error| format!("无法写入清单文件：{error}"))?;

        // 目标可以是 .tgz 文件，也可以是目录；目录下统一生成含 Compose 版本号的离线包文件名。
        let archive_path = if target.is_dir()
            || matches!(
                target.extension().and_then(|ext| ext.to_str()),
                None | Some("tar")
            ) {
            target.join(bundle_file_name(&arch, &version))
        } else {
            target.clone()
        };
        let archive_parent = archive_path
            .parent()
            .ok_or_else(|| "所选保存位置无效，请重新选择".to_string())?;
        fs::create_dir_all(archive_parent).map_err(|error| format!("无法创建保存目录：{error}"))?;
        write_archive(&staging, &archive_path)?;

        let size = fs::metadata(&archive_path)
            .map(|meta| meta.len())
            .unwrap_or(engine_size + compose_size);
        let mut hasher = Sha256::new();
        let mut file =
            fs::File::open(&archive_path).map_err(|error| format!("无法读取离线包：{error}"))?;
        let mut buffer = vec![0u8; 256 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| format!("无法读取离线包：{error}"))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }

        on_event(&DockerBundleProgress {
            stage: "done".to_string(),
            part: String::new(),
            downloaded: size,
            total: size,
        });
        log::info!(
            target: "docker-bundle",
            "Docker 离线包已生成：架构={arch} 大小={size} 路径={}",
            archive_path.display()
        );
        Ok(DockerBundleResult {
            arch: arch.clone(),
            path: archive_path.to_string_lossy().to_string(),
            size_bytes: size,
            sha256: hex(&hasher.finalize()),
            engine_sha256: engine_sha,
            compose_sha256: compose_sha,
        })
    })();

    let _ = fs::remove_dir_all(&staging);
    result
}

/// 进程内生成 tar.gz，避免依赖目标平台是否安装 tar。
fn write_archive(source: &Path, archive_path: &Path) -> Result<(), String> {
    let staged = archive_path.with_file_name(format!(
        ".{}.{}.part",
        archive_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "docker-bundle.tgz".to_string()),
        crate::core::backup::unique_suffix()
    ));
    let result = (|| -> Result<(), String> {
        let file = fs::File::create(&staged).map_err(|error| format!("无法创建离线包：{error}"))?;
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut entries = fs::read_dir(source)
            .map_err(|error| format!("无法读取临时目录：{error}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("无法读取临时目录：{error}"))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                builder
                    .append_dir_all(&name, &path)
                    .map_err(|error| format!("打包失败：{error}"))?;
            } else {
                builder
                    .append_path_with_name(&path, &name)
                    .map_err(|error| format!("打包失败：{error}"))?;
            }
        }
        let encoder = builder
            .into_inner()
            .map_err(|error| format!("打包失败：{error}"))?;
        let mut file = encoder
            .finish()
            .map_err(|error| format!("压缩失败：{error}"))?;
        file.flush().map_err(|error| format!("写入失败：{error}"))?;
        file.sync_all()
            .map_err(|error| format!("写入失败：{error}"))?;
        drop(file);
        let previous = archive_path.with_file_name(format!(
            ".{}.{}.previous",
            archive_path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| "docker-bundle.tgz".to_string()),
            crate::core::backup::unique_suffix()
        ));
        let had_previous = crate::core::backup::swap_staged(&staged, archive_path, &previous)
            .map_err(|failure| {
                log::error!(target: "docker-bundle", "保存离线包失败：{:?}", failure.stage);
                "无法保存离线包，请检查目标位置是否可写".to_string()
            })?;
        let _ = crate::core::backup::discard_previous(&previous, had_previous);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

fn upload_docker_bundle_blocking(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    local_path: String,
    remote_dir: String,
) -> Result<String, String> {
    upload_docker_bundle_with_progress(host, port, user, key_path, local_path, remote_dir, None)
}

/// 上传并解压离线包；`progress` 用于把已上传字节数回传给调用方。
pub(crate) fn upload_docker_bundle_with_progress(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    local_path: String,
    remote_dir: String,
    progress: Option<InputProgress>,
) -> Result<String, String> {
    let key = crate::commands::remote_ssh::resolve_existing_key(key_path, &host)?;
    let local = PathBuf::from(local_path.trim());
    if !local.is_file() {
        return Err("所选离线包不存在，请重新下载".to_string());
    }
    let dir = remote_dir.trim().trim_end_matches('/');
    if dir.is_empty() || !dir.starts_with('/') {
        return Err("远程离线介质目录必须是绝对路径".to_string());
    }
    if dir.contains(['\0', '\n', '\r']) {
        return Err("远程离线介质目录无效".to_string());
    }
    let name = local
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or_else(|| "离线包文件名无效".to_string())?;
    let remote = format!("{dir}/{name}");

    crate::commands::remote_update::upload_file_with_progress(
        &host,
        port,
        &user,
        key.as_deref(),
        &local,
        &remote,
        progress,
    )?;

    // 远程目标为 Linux，tar 属于基础组件；解包结果统一落到 docker-engine 目录，
    // 与既有安装入口使用的路径保持一致。
    let script = format!(
        "set -e\nDIR={dir}\nNAME={name}\nmkdir -p \"$DIR\"\ncd \"$DIR\"\nrm -rf \"docker-engine\"\nmkdir -p \"docker-engine\"\ntar -xzf \"$NAME\" -C \"docker-engine\"\necho \"DOCKER_BUNDLE_DIR=$DIR/docker-engine\"\n",
        dir = shell_quote(dir),
        name = shell_quote(&name)
    );
    let output =
        crate::commands::remote_ssh::run_ssh_script(&host, port, &user, key.as_deref(), &script)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("目标机解包离线包失败：{stderr}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("DOCKER_BUNDLE_DIR=").map(str::to_string))
        .unwrap_or_else(|| format!("{dir}/docker-engine")))
}

pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// 复用已生成的离线包前先确认内容完整，避免把半截文件再次下发到目标机。
pub(crate) fn bundle_archive_is_complete(path: &Path) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let Ok(entries) = archive.entries() else {
        return false;
    };
    let mut has_engine = false;
    let mut has_compose = false;
    for entry in entries.flatten() {
        let Ok(entry_path) = entry.path() else {
            continue;
        };
        let name = entry_path.to_string_lossy().to_string();
        let base = name.rsplit('/').next().unwrap_or("");
        has_engine |= base.starts_with("docker-") && base.ends_with(".tgz");
        has_compose |= base == "docker-compose";
    }
    has_engine && has_compose
}

/// 远程与本机共用同一份安装脚本；`ENGINE_DIR` 由调用方注入。
pub(crate) fn install_script() -> &'static str {
    include_str!("../../../shell/docker-engine-install.sh")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_only_documented_architectures() {
        assert!(is_supported_arch("x86_64"));
        assert!(is_supported_arch("aarch64"));
        assert!(!is_supported_arch("armv7"));
        assert!(!is_supported_arch("../etc"));
    }

    #[test]
    fn catalog_lists_both_architectures_with_cache_state() {
        let (entries, _warnings) = arch_entries(&std::env::temp_dir(), false);
        assert!(entries.iter().any(|entry| entry.arch == "x86_64"));
        assert!(entries.iter().any(|entry| entry.arch == "aarch64"));
        assert!(entries
            .iter()
            .any(|entry| entry.version == ENGINE_VERSION && entry.label.contains("AMD64")));
        assert!(entries
            .iter()
            .any(|entry| entry.version == ENGINE_VERSION && entry.label.contains("ARM64")));
    }

    #[test]
    fn cache_path_uses_arch_and_version_file_name() {
        let path = bundle_cache_path("aarch64", "27.5.1").unwrap();
        assert!(path.ends_with(format!(
            "docker-bundles/docker-bundle-aarch64-27.5.1-compose-{}.tgz",
            compose_version_plain()
        )));

        assert_eq!(
            parse_bundle_file_name("docker-bundle-aarch64-29.10.2-compose-2.24.7.tgz"),
            Some((
                "aarch64".to_string(),
                "29.10.2".to_string(),
                Some("2.24.7".to_string())
            ))
        );
        assert_eq!(
            parse_bundle_file_name("docker-bundle-x86_64-24.0.9.tgz"),
            Some(("x86_64".to_string(), "24.0.9".to_string(), None))
        );
    }

    #[test]
    fn builds_fixed_official_urls() {
        let engine = engine_urls("x86_64", ENGINE_VERSION);
        assert!(engine[0].ends_with("/x86_64/docker-24.0.9.tgz"));
        assert!(engine.iter().all(|url| url.contains("24.0.9")));
        let compose = compose_urls("aarch64");
        assert!(compose[0].ends_with("/v2.24.7/docker-compose-linux-aarch64"));
    }

    #[test]
    fn quotes_shell_values() {
        assert_eq!(shell_quote("/opt/a b"), "'/opt/a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    #[ignore = "需要网络，手动验证真实下载与组装"]
    fn downloads_and_assembles_both_architectures() {
        let root = std::env::temp_dir().join(format!(
            "docker-bundle-live-{}",
            crate::core::backup::unique_suffix()
        ));
        fs::create_dir_all(&root).unwrap();
        let sink = |_: &DockerBundleProgress| {};
        for arch in ["x86_64", "aarch64"] {
            let target = root.join(format!("docker-bundle-{arch}-{ENGINE_VERSION}.tgz"));
            let result = download_docker_bundle_blocking(
                arch.to_string(),
                ENGINE_VERSION.to_string(),
                target.to_string_lossy().to_string(),
                &sink,
            )
            .unwrap();
            assert!(result.size_bytes > 50 * 1024 * 1024);
            assert_eq!(result.arch, arch);
            let file = fs::File::open(&result.path).unwrap();
            let decoder = flate2::read::GzDecoder::new(file);
            let mut archive = tar::Archive::new(decoder);
            let names = archive
                .entries()
                .unwrap()
                .map(|entry| entry.unwrap().path().unwrap().to_string_lossy().to_string())
                .collect::<Vec<_>>();
            assert!(names.iter().any(|name| name.ends_with("docker-compose")));
            assert!(names
                .iter()
                .any(|name| name.contains(&format!("docker-{ENGINE_VERSION}.tgz"))));
            assert!(names.iter().any(|name| name.ends_with("manifest.json")));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
