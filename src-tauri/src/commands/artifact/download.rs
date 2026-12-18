//! 交付包下载、解包、安装与本地缓存清理。
//!
//! 下载内容先落临时文件，校验通过后保留原包；部署准备时才解包，并拒绝绝对路径、
//! 父目录跳转与符号链接，避免压缩包把文件写到目标目录之外。

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{ipc::Channel, AppHandle};

use super::*;
use crate::commands::bundle::{archive_metadata, read_archive_index, sha256_path, ArchiveIndex};
use crate::core::backup;

pub(crate) const MAX_ARTIFACT_BYTES: u64 = 5 * 1024 * 1024 * 1024;
pub(super) static BUNDLE_CACHE_LOCK: Mutex<()> = Mutex::new(());
static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
pub(super) fn fetch_artifact_release_blocking(
    app: AppHandle,
    id: String,
    run_id: Option<i64>,
) -> Result<ArtifactRelease, String> {
    let config_root = config_dir(&app)?;
    let sources = load_sources(&app)?;
    let source = sources
        .iter()
        .find(|item| item.id == id)
        .ok_or_else(|| "制品源不存在".to_string())?;

    if source.kind == "url" {
        let mut release = url_release(source)?;
        attach_local_bundle(&config_root, source, &mut release);
        return Ok(release);
    }

    let token = source_token(&config_root, source)?
        .ok_or_else(|| "尚未配置云效个人访问令牌，请在设置中选择令牌".to_string())?;

    if let Some(run_id) = run_id.filter(|value| *value > 0) {
        let detail_url = format!(
            "{FLOW_API}/{}/pipelines/{}/runs/{}",
            source.org_id, source.pipeline_id, run_id
        );
        let detail = http_get_json(&token, &detail_url)?;
        let mut release = release_from_flow_detail(source, run_id, &detail)?
            .ok_or_else(|| "未在该运行中找到构建物上传结果".to_string())?;
        attach_local_bundle(&config_root, source, &mut release);
        return Ok(release);
    }

    load_flow_release_page(&config_root, source, &token, 1)?
        .items
        .into_iter()
        .next()
        .ok_or_else(|| "没有找到包含构建物的成功运行".to_string())
}

pub(super) fn validate_download_url(url: &str, source: &ArtifactSource) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "下载地址格式无效".to_string())?;
    if parsed.scheme() != "https" {
        return Err("仅允许通过 HTTPS 下载交付包".to_string());
    }
    let host = parsed.host_str().unwrap_or_default();

    if source.kind == "url" {
        let expected = reqwest::Url::parse(source.download_url.trim())
            .map_err(|_| "制品源下载地址格式无效".to_string())?;
        if parsed.as_str() != expected.as_str() {
            return Err("下载地址与制品源配置不一致，已拒绝请求".to_string());
        }
        return Ok(());
    }

    let allowed = host == "aliyuncs.com"
        || host.ends_with(".aliyuncs.com")
        || host == "aliyun.com"
        || host.ends_with(".aliyun.com");
    if !allowed {
        return Err(format!("构建物下载域名不在允许范围内：{host}"));
    }
    Ok(())
}

pub(super) fn download_to_file(
    url: &str,
    target: &Path,
    expect_total: u64,
    on_event: &Channel<DownloadProgress>,
) -> Result<(u64, String), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(1800))
        .build()
        .map_err(|e| format!("创建下载客户端失败：{e}"))?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|e| format!("下载构建物失败：{e}"))?;
    if !response.status().is_success() {
        return Err(format!("下载构建物失败：HTTP {}", response.status()));
    }
    let total = response.content_length().unwrap_or(expect_total);
    if total > MAX_ARTIFACT_BYTES {
        return Err(format!("构建物体积超过限制：{total} 字节"));
    }
    let mut file = fs::File::create(target).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut buffer = vec![0u8; 256 * 1024];
    let mut downloaded: u64 = 0;
    use md5::{Digest, Md5};
    let mut hasher = Md5::new();
    loop {
        let read = response
            .read(&mut buffer)
            .map_err(|e| format!("读取下载数据失败：{e}"))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])
            .map_err(|e| format!("写入临时文件失败：{e}"))?;
        hasher.update(&buffer[..read]);
        downloaded += read as u64;
        if downloaded > MAX_ARTIFACT_BYTES {
            drop(file);
            let _ = fs::remove_file(target);
            return Err("构建物实际体积超过限制，已中止下载".to_string());
        }
        let _ = on_event.send(DownloadProgress {
            stage: "download".to_string(),
            downloaded,
            total,
        });
    }
    file.flush().map_err(|e| format!("写入临时文件失败：{e}"))?;
    drop(file);
    let digest = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((downloaded, digest))
}

/// 直接读取 gzip/tar 流解包，不依赖系统 tar。
///
/// Windows 自带 tar 与 macOS/Linux 的 tar 在文件名编码、退出码上存在差异：
/// 包含中文文件名的交付包可能在 Windows 上中途失败，且失败原因只留在子进程
/// stderr 里。这里逐条校验并写入，仍拒绝绝对路径、父目录跳转、链接与特殊文件。
pub(super) fn safe_extract(archive: &Path, dest: &Path) -> Result<usize, String> {
    let file = fs::File::open(archive).map_err(|error| {
        log::error!(
            target: "artifact",
            "打开交付包失败：{}：{error}",
            archive.display()
        );
        "无法读取交付包，请重新下载后重试".to_string()
    })?;
    let mut tar = tar::Archive::new(flate2::read::MultiGzDecoder::new(file));
    let entries = tar.entries().map_err(|error| {
        log::error!(
            target: "artifact",
            "读取交付包失败：{}：{error}",
            archive.display()
        );
        "构建物不是有效的 tar.gz 压缩包，请重新下载后重试".to_string()
    })?;

    fs::create_dir_all(dest).map_err(|e| format!("创建解包目录失败：{e}"))?;
    let mut directories: Vec<(PathBuf, u32)> = Vec::new();
    let mut count = 0usize;

    for entry in entries {
        let mut entry = entry.map_err(|error| {
            log::error!(target: "artifact", "读取交付包条目失败：{error}");
            "构建物不是有效的 tar.gz 压缩包，请重新下载后重试".to_string()
        })?;
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() {
            continue;
        }
        let raw = entry.path_bytes().to_vec();
        let name = std::str::from_utf8(&raw)
            .map_err(|_| {
                log::error!(
                    target: "artifact",
                    "交付包文件名不是有效的 UTF-8：{}",
                    String::from_utf8_lossy(&raw)
                );
                "交付包包含无法识别的文件名，请使用支持的文件名重新打包".to_string()
            })?
            .to_string();
        if !is_safe_entry(&name) {
            return Err(format!("构建物包含非法路径：{name}"));
        }
        let is_file = kind.is_file() || kind.is_contiguous();
        if !is_file && !kind.is_dir() {
            return Err("交付包包含链接或特殊文件，无法解压，请重新打包后重试".to_string());
        }
        count += 1;
        let target = dest.join(&name);
        if kind.is_dir() {
            fs::create_dir_all(&target).map_err(|error| unpack_error(&name, &error))?;
            directories.push((target, entry.header().mode().unwrap_or(0o755)));
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| unpack_error(&name, &error))?;
        }
        let mut output = fs::File::create(&target).map_err(|error| unpack_error(&name, &error))?;
        std::io::copy(&mut entry, &mut output).map_err(|error| unpack_error(&name, &error))?;
        output
            .flush()
            .map_err(|error| unpack_error(&name, &error))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = permission_mode(entry.header().mode().unwrap_or(0o644), 0o644);
            fs::set_permissions(&target, fs::Permissions::from_mode(mode))
                .map_err(|error| unpack_error(&name, &error))?;
        }
    }

    #[cfg(unix)]
    for (path, mode) in directories.iter().rev() {
        use std::os::unix::fs::PermissionsExt;
        let mode = permission_mode(*mode, 0o755);
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|error| unpack_error(&path.to_string_lossy(), &error))?;
    }
    #[cfg(not(unix))]
    let _ = directories;

    Ok(count)
}

fn unpack_error(name: &str, error: &std::io::Error) -> String {
    log::error!(target: "artifact", "解包交付包失败：文件={name}：{error}");
    "解包交付包失败，请确认磁盘空间充足后重试".to_string()
}

/// 不放大归档声明的权限：去掉组和其他用户的写权限，保留可执行位等其余属性。
#[cfg(unix)]
pub(super) fn permission_mode(mode: u32, default: u32) -> u32 {
    let mode = mode & 0o777;
    if mode == 0 {
        default
    } else {
        mode & !0o022
    }
}

pub(super) fn is_safe_entry(name: &str) -> bool {
    if name.is_empty() || name.contains('\0') {
        return false;
    }
    if name.starts_with('/') || name.contains('\\') {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes.len() > 2 && bytes[1] == b':' {
        return false;
    }
    !name
        .split(|ch| ch == '/' || ch == '\\')
        .any(|part| part == ".." || !is_portable_component(part))
}

/// Windows 会把保留设备名、结尾的点和空格解释成特殊对象，也会把冒号当成
/// 备用数据流。交付包在 macOS、Linux 与 Windows 上共用，统一拒绝这类名称，
/// 避免同一份交付包在 Windows 上解出不同的文件。
fn is_portable_component(part: &str) -> bool {
    if part.is_empty() || part == "." {
        return true;
    }
    if part.ends_with('.') || part.ends_with(' ') || part.contains(':') {
        return false;
    }
    if part
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    let stem = part
        .split('.')
        .next()
        .unwrap_or(part)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "COM¹"
            | "COM²"
            | "COM³"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "LPT¹"
            | "LPT²"
            | "LPT³"
    )
}

pub(super) fn validate_layout(dir: &Path) -> Result<(String, String), String> {
    if !dir.join("bundle.json").is_file() {
        return Err("构建物缺少 bundle.json，可能不是 deploy-desktop 交付包".to_string());
    }
    // 结构、文件清单与摘要都在描述符里校验，客户端不再假设固定目录结构。
    let bundle = crate::commands::bundle::Bundle::load(dir)?;
    bundle.verify_payload()?;
    let version = validate_artifact_version(bundle.version())?.to_string();
    Ok((version, bundle.metadata().commit_short.clone()))
}

pub(super) fn install_artifact_archive(
    archive: &Path,
    dest: &Path,
    version: &str,
) -> Result<ArtifactBundle, String> {
    let staged = dest.with_file_name(format!(
        ".unpack-{}-{}-{}",
        std::process::id(),
        now_millis(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        safe_extract(archive, &staged)?;
        inspect_local_tree(&staged, 0)?;
        let (bundle_version, commit) = validate_layout(&staged)?;
        let files = payload_file_count(&staged);
        if bundle_version != version {
            return Err(format!("交付包版本不匹配：选择的版本为 {version}，包内版本为 {bundle_version}，请重新选择或重新构建"));
        }
        let previous = staged.with_extension("previous");
        let had_previous = backup::swap_staged(&staged, dest, &previous).map_err(|failure| {
            match failure.stage {
                backup::SwapStage::MoveAside => {
                    format!("保留已有交付包失败：{}", failure.error)
                }
                backup::SwapStage::Install => match failure.rollback {
                    Ok(()) => format!("保存交付包失败：{}", failure.error),
                    Err(restore_error) => format!(
                        "保存交付包失败：{}；恢复原交付包失败：{}",
                        failure.error, restore_error
                    ),
                },
            }
        })?;
        let _ = backup::discard_previous(&previous, had_previous);
        Ok(ArtifactBundle {
            dir: dest.to_string_lossy().to_string(),
            version: bundle_version,
            commit,
            files,
            md5: String::new(),
            size_bytes: 0,
        })
    })();
    if let Err(error) = fs::remove_dir_all(&staged) {
        if staged.exists() {
            log::warn!(
                target: "artifact",
                "清理临时解包目录失败：{}：{error}",
                staged.display()
            );
        }
    }
    result
}

pub(super) fn download_artifact_blocking(
    app: AppHandle,
    id: String,
    release: ArtifactRelease,
    on_event: Channel<DownloadProgress>,
) -> Result<ArtifactDownload, String> {
    if release.download_url.trim().is_empty() {
        return Err("下载地址为空".to_string());
    }
    let dir = config_dir(&app)?;
    validate_source_id(&id)?;
    let source = load_sources(&app)?
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| "制品源不存在".to_string())?;
    let download_url = if source.kind == "url" {
        source.download_url.trim().to_string()
    } else {
        release.download_url.trim().to_string()
    };
    validate_download_url(&download_url, &source)?;

    let version = validate_artifact_version(&release.version)?.to_string();
    if source.kind == "url" && url_release(&source)?.version != version {
        return Err("制品源版本已变更，请刷新列表后重新选择".to_string());
    }
    let safe_version = safe_version_key(&version);

    let source_dir = super::cache::bundles_dir(&dir).join(&id);
    fs::create_dir_all(&source_dir).map_err(|error| format!("创建交付包缓存目录失败：{error}"))?;
    let archive = archive_path(&source_dir, &safe_version);
    log::info!(
        target: "artifact",
        "开始下载交付包：来源={id} 版本={version} 运行=#{} 预计大小={} 字节 地址={}",
        release.run_id,
        release.size_bytes,
        crate::logging::safe_url(&download_url)
    );

    let temp = source_dir.join(format!(
        ".download-{}-{}-{}.tgz",
        std::process::id(),
        now_millis(),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = on_event.send(DownloadProgress {
        stage: "download".to_string(),
        downloaded: 0,
        total: release.size_bytes,
    });
    let downloaded = download_to_file(&download_url, &temp, release.size_bytes, &on_event);
    let (size, digest) = match downloaded {
        Ok(result) => result,
        Err(error) => {
            let _ = fs::remove_file(&temp);
            log::error!(target: "artifact", "下载交付包失败：来源={id} 版本={version}：{error}");
            return Err(error);
        }
    };
    log::info!(
        target: "artifact",
        "下载完成：来源={id} 版本={version} 实际大小={size} 字节 MD5={digest}"
    );

    if !release.md5.trim().is_empty() && !digest.eq_ignore_ascii_case(release.md5.trim()) {
        let _ = fs::remove_file(&temp);
        log::error!(
            target: "artifact",
            "构建物 MD5 不一致：来源={id} 版本={version} 期望={} 实际={digest}",
            release.md5
        );
        return Err(format!(
            "构建物校验失败：期望 MD5 {}，实际 {}",
            release.md5, digest
        ));
    }

    let _ = on_event.send(DownloadProgress {
        stage: "verify".to_string(),
        downloaded: size,
        total: size,
    });
    log::info!(target: "artifact", "开始校验交付包压缩包：来源={id} 版本={version}");
    let saved = (|| {
        let index = index_downloaded_archive(&temp, &source, &version)?;
        let _guard = BUNDLE_CACHE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        update_sources(&app, |sources| {
            let current = current_source(sources, &source)?;
            save_downloaded_archive(&temp, &archive, &index)?;
            current.last_bundle_dir.clear();
            current.last_version.clone_from(&version);
            Ok(())
        })
    })();
    if let Err(error) = saved {
        let _ = fs::remove_file(&temp);
        log::error!(target: "artifact", "保存交付包失败：来源={id} 版本={version}：{error}");
        return Err(error);
    }

    log::info!(
        target: "artifact",
        "交付包已下载：来源={id} 版本={version} 文件={} 大小={size} 字节",
        archive.display()
    );
    let _ = on_event.send(DownloadProgress {
        stage: "done".to_string(),
        downloaded: size,
        total: size,
    });

    Ok(ArtifactDownload {
        archive: archive.to_string_lossy().to_string(),
        version,
        size_bytes: size,
    })
}

pub(super) fn index_downloaded_archive(
    archive: &Path,
    source: &ArtifactSource,
    version: &str,
) -> Result<ArchiveIndex, String> {
    let metadata = archive_metadata(archive)
        .ok_or_else(|| "交付包缺少可用的描述信息，请重新下载后重试".to_string())?;
    if metadata.version.trim() != version {
        return Err(format!(
            "交付包版本不匹配：选择的版本为 {version}，包内版本为 {}，请重新选择或重新构建",
            metadata.version.trim()
        ));
    }
    Ok(ArchiveIndex {
        metadata,
        sha256: sha256_path(archive)?,
        source_key: archive_source_key(source),
    })
}

fn write_archive_index(archive: &Path, index: &ArchiveIndex) -> Result<(), String> {
    let content = serde_json::to_string(index)
        .map_err(|error| format!("生成原始交付包元数据失败：{error}"))?;
    crate::core::atomic_file::write_text_atomic(
        &archive.with_extension("meta.json"),
        &content,
        crate::core::atomic_file::FilePermission::Default,
    )
    .map_err(|error| format!("保存原始交付包元数据失败：{error}"))
}

pub(super) fn save_downloaded_archive(
    temporary: &Path,
    archive: &Path,
    index: &ArchiveIndex,
) -> Result<(), String> {
    if let Err(error) = fs::remove_file(archive.with_extension("meta.json")) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("无法替换原始交付包元数据：{error}"));
        }
    }
    persist_downloaded_archive(temporary, archive)?;
    if let Err(error) = write_archive_index(archive, index) {
        log::warn!(target: "artifact", "保存原始交付包元数据失败：{}：{error}", archive.display());
    }
    Ok(())
}

/// 制品源目录下的原始交付包路径。
pub(super) fn archive_path(source_dir: &Path, safe_version: &str) -> PathBuf {
    source_dir.join(format!("{safe_version}.tgz"))
}

pub(super) fn prepared_bundle_dir(archive: &Path, digest: &str) -> PathBuf {
    archive.with_file_name(".prepared").join(digest)
}

/// 需要使用交付包时再解压：已有解压目录直接复用，否则从保留的原包解压并完整校验。
pub(super) fn prepare_cached_bundle(
    config_root: &Path,
    source: &ArtifactSource,
    version: &str,
) -> Result<ArtifactBundle, String> {
    let release = ArtifactRelease { version: version.to_string(), ..Default::default() };
    if let Some(archive) = cached_bundle_archive(config_root, source, &release) {
        let digest = sha256_path(&archive)?;
        let dest = prepared_bundle_dir(&archive, &digest);
        let index = read_archive_index(&archive);
        if index.as_ref().is_some_and(|index| {
            !index.sha256.is_empty() && index.sha256 != digest
        }) {
            return Err("原始交付包校验失败，请重新下载该版本".to_string());
        }
        let bundle = match validated_bundle(&dest, version) {
            Ok(bundle) => bundle,
            Err(_) => install_artifact_archive(&archive, &dest, version)?,
        };
        if index.is_none_or(|index| index.sha256.is_empty()) {
            if let Some(metadata) = archive_metadata(&archive) {
                let _ = write_archive_index(&archive, &ArchiveIndex {
                    metadata,
                    sha256: digest,
                    source_key: archive_source_key(source),
                });
            }
        }
        return Ok(bundle);
    }
    let dir = cached_bundle_dir(config_root, source, &release)
        .ok_or_else(|| format!("版本 {version} 尚未下载到本机"))?;
    validated_bundle(&dir, version)
}

fn validated_bundle(dir: &Path, version: &str) -> Result<ArtifactBundle, String> {
    if !dir.is_dir() {
        return Err("本地交付包目录不存在".to_string());
    }
    inspect_local_tree(dir, 0)?;
    let (bundle_version, commit) = validate_layout(dir)?;
    if bundle_version != version {
        return Err("本地交付包版本与所选版本不一致，请重新下载该版本".to_string());
    }
    Ok(ArtifactBundle {
        dir: dir.to_string_lossy().to_string(),
        version: bundle_version,
        commit,
        md5: String::new(),
        size_bytes: 0,
        files: payload_file_count(dir),
    })
}

/// 把下载文件改名到同目录的稳定文件名；Windows 上目标已存在时先换出旧文件，
/// 新文件保存失败则恢复旧文件，避免重下一次损坏的包后丢失上一次可用原包。
fn persist_downloaded_archive(temporary: &Path, target: &Path) -> Result<(), String> {
    let Err(error) = fs::rename(temporary, target) else {
        return Ok(());
    };
    if !fs::symlink_metadata(target).is_ok_and(|metadata| metadata.is_file()) {
        return Err(format!("保存原始交付包失败：{error}"));
    }

    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("archive");
    let backup = target.with_file_name(format!(
        ".{file_name}.previous-{}-{}",
        std::process::id(),
        now_millis()
    ));
    fs::rename(target, &backup)
        .map_err(|error| format!("保留已有原始交付包失败：{error}"))?;
    match fs::rename(temporary, target) {
        Ok(()) => {
            let _ = fs::remove_file(&backup);
            Ok(())
        }
        Err(error) => {
            let restore = fs::rename(&backup, target);
            match restore {
                Ok(()) => Err(format!("保存原始交付包失败：{error}")),
                Err(restore_error) => Err(format!(
                    "保存原始交付包失败：{error}；恢复旧文件失败：{restore_error}"
                )),
            }
        }
    }
}

pub(super) fn count_files(dir: &Path) -> usize {
    let mut total = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                total += count_files(&path);
            } else if path.is_file() {
                total += 1;
            }
        }
    }
    total
}

/// 部署内容文件数：交给界面的数字与部署计划保持一致，不含描述文件本身。
pub(super) fn payload_file_count(dir: &Path) -> usize {
    match crate::commands::bundle::Bundle::load(dir) {
        Ok(bundle) => bundle.payload_file_count(),
        Err(_) => count_files(dir),
    }
}

// 本地目录与压缩包共用同一结构检查；不跟随符号链接，避免部署时访问包外文件。
pub(super) fn inspect_local_tree(dir: &Path, depth: usize) -> Result<(usize, u64), String> {
    if depth > 128 {
        return Err("交付包目录层级过深，请检查后重试".to_string());
    }
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in fs::read_dir(dir).map_err(|e| format!("读取交付包目录失败：{e}"))? {
        let entry = entry.map_err(|e| format!("读取交付包文件失败：{e}"))?;
        let meta =
            fs::symlink_metadata(entry.path()).map_err(|e| format!("检查交付包文件失败：{e}"))?;
        if meta.is_dir() {
            let (nested_count, nested_bytes) = inspect_local_tree(&entry.path(), depth + 1)?;
            count += nested_count;
            bytes = bytes.saturating_add(nested_bytes);
        } else if meta.is_file() {
            count += 1;
            bytes = bytes.saturating_add(meta.len());
        } else {
            return Err("交付包包含链接或特殊文件，请选择仅含普通文件的交付包".to_string());
        }
        if count > 200_000 || bytes > MAX_ARTIFACT_BYTES * 4 {
            return Err("交付包解压后体积或文件数量超过限制，请检查后重试".to_string());
        }
    }
    Ok((count, bytes))
}

pub(super) fn prepare_local_bundle(
    path: &Path,
    cache_root: &Path,
) -> Result<ArtifactBundle, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("读取所选制品失败：{e}"))?;
    if meta.file_type().is_symlink() {
        return Err("请选择交付包原文件或目录，不能使用符号链接".to_string());
    }
    let source = fs::canonicalize(path).map_err(|e| format!("读取所选制品失败：{e}"))?;
    let extracted = if meta.is_dir() {
        None
    } else if meta.is_file() {
        let name = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if !name.ends_with(".tgz") && !name.ends_with(".tar.gz") {
            return Err("请选择 .tgz、.tar.gz 交付包，或已解压的交付包目录".to_string());
        }
        if meta.len() > MAX_ARTIFACT_BYTES {
            return Err("交付包超过 5 GiB，请检查所选文件".to_string());
        }
        fs::create_dir_all(cache_root).map_err(|e| format!("创建交付包目录失败：{e}"))?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "无法生成交付包目录，请检查系统时间".to_string())?
            .as_nanos();
        let dest = cache_root.join(format!("local-{}-{stamp}", std::process::id()));
        fs::create_dir(&dest).map_err(|e| format!("创建解压目录失败：{e}"))?;
        if let Err(error) = safe_extract(&source, &dest) {
            if let Err(cleanup) = fs::remove_dir_all(&dest) {
                log::warn!(
                    target: "artifact",
                    "清理本地解包目录失败：{}：{cleanup}",
                    dest.display()
                );
            }
            return Err(error);
        }
        Some(dest)
    } else {
        return Err("所选制品不是普通文件或目录，请重新选择".to_string());
    };
    let dir = extracted.as_deref().unwrap_or(&source);
    let result = (|| {
        let (_, bytes) = inspect_local_tree(dir, 0)?;
        let (version, commit) = validate_layout(dir)?;
        let files = payload_file_count(dir);
        Ok(ArtifactBundle {
            dir: dir.to_string_lossy().to_string(),
            version,
            commit,
            md5: String::new(),
            size_bytes: bytes,
            files,
        })
    })();
    if result.is_err() {
        if let Some(dest) = extracted {
            if let Err(cleanup) = fs::remove_dir_all(&dest) {
                log::warn!(
                    target: "artifact",
                    "清理本地解包目录失败：{}：{cleanup}",
                    dest.display()
                );
            }
        }
    }
    result
}

pub(super) fn dir_size_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.metadata() {
            Ok(meta) if meta.is_dir() => total += dir_size_bytes(&path),
            Ok(meta) => total += meta.len(),
            Err(_) => {}
        }
    }
    total
}

pub(super) fn delete_local_bundle_blocking(
    app: AppHandle,
    id: String,
) -> Result<LocalBundleRemoval, String> {
    let _guard = BUNDLE_CACHE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let id = id.trim();
    validate_source_id(id)?;

    if !load_sources(&app)?.iter().any(|item| item.id == id) {
        return Err("制品源不存在".to_string());
    }

    let config_root = config_dir(&app)?;
    let removal = remove_bundle_tree(&config_root, id)?;
    crate::commands::projects::clear_bundle_dir(Path::new(&removal.dir));
    update_sources(&app, |sources| {
        if let Some(current) = sources.iter_mut().find(|item| item.id == id) {
            current.last_version.clear();
            current.last_bundle_dir.clear();
        }
        Ok(())
    })?;

    Ok(removal)
}

pub(super) fn remove_bundle_tree(
    config_root: &Path,
    id: &str,
) -> Result<LocalBundleRemoval, String> {
    let root = super::cache::bundles_dir(config_root).join(id);
    if !root.is_dir() {
        return Err(format!("本地缓存目录不存在：{}", root.display()));
    }

    let freed_bytes = dir_size_bytes(&root);
    fs::remove_dir_all(&root).map_err(|e| format!("删除本地交付包失败：{e}"))?;

    Ok(LocalBundleRemoval {
        dir: root.to_string_lossy().to_string(),
        freed_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_archive_replaces_the_previous_file() {
        let base = std::env::temp_dir().join(format!(
            "deploy-archive-persist-{}-{}",
            std::process::id(),
            now_millis()
        ));
        fs::create_dir_all(&base).unwrap();
        let temporary = base.join(".download.tgz");
        let target = base.join("1.2.3.tgz");
        fs::write(&target, b"old").unwrap();
        fs::write(&temporary, b"new").unwrap();

        persist_downloaded_archive(&temporary, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(!temporary.exists());

        let _ = fs::remove_dir_all(&base);
    }
}
