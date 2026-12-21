//! 一键安装 Docker 与 Compose。
//!
//! 目标主机缺少 Docker 时，界面只需要一次点击：这里负责探测目标架构、准备对应
//! 架构的离线包、上传到目标机并解压，最后执行安装脚本。下载地址与版本沿用
//! `docker_bundle` 的固定来源，前端不参与任何地址拼装。

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use tauri::ipc::Channel;

use super::docker_bundle::{
    bundle_cache_dir_for_app, bundle_cache_path_for_app, download_docker_bundle_blocking,
    find_existing_bundle_path, upload_docker_bundle_with_progress, DockerBundleProgress,
    COMPOSE_VERSION, ENGINE_VERSION,
};
use super::docker_engine::{DockerInstallResult, DockerInstallStep};

/// 目标机缺少免密 sudo 时，安装脚本会直接失败，这里提前给出可执行的提示。
const REMOTE_MEDIA_DIR: &str = "/opt/deploy-media";

pub(crate) type ProgressSink = Arc<dyn Fn(&DockerAutoInstallProgress) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerAutoInstallProgress {
    /// detect | download | upload | install | done
    pub stage: String,
    pub message: String,
    pub downloaded: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerAutoInstallResult {
    pub success: bool,
    pub arch: String,
    pub steps: Vec<DockerInstallStep>,
    pub docker_version: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerPredownloadResult {
    pub arch: String,
    pub version: String,
    pub path: String,
    pub size_bytes: u64,
}

/// 提前下载：按目标架构把离线包下载到本机缓存，供之后无网络时的一键安装直接使用。
#[tauri::command]
pub async fn predownload_docker_bundle(
    app: tauri::AppHandle,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    key_path: Option<String>,
    arch: Option<String>,
    engine_version: Option<String>,
    on_event: Channel<DockerAutoInstallProgress>,
) -> Result<DockerPredownloadResult, String> {
    crate::commands::blocking::run(move || {
        let sink: ProgressSink = Arc::new(move |progress: &DockerAutoInstallProgress| {
            let _ = on_event.send(progress.clone());
        });
        predownload_docker_bundle_blocking(
            &app,
            host,
            port,
            user,
            key_path,
            arch,
            engine_version,
            sink,
        )
    })
    .await
}

pub(crate) fn predownload_docker_bundle_blocking(
    app: &tauri::AppHandle,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    key_path: Option<String>,
    arch: Option<String>,
    engine_version: Option<String>,
    on_event: ProgressSink,
) -> Result<DockerPredownloadResult, String> {
    let chosen = arch
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let arch = match chosen {
        Some(value) => resolve_requested_arch(Some(value), "")?,
        None => {
            on_event(&DockerAutoInstallProgress {
                stage: "detect".to_string(),
                message: "正在检测目标主机架构".to_string(),
                downloaded: 0,
                total: 0,
            });
            detect_target(
                host.as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty()),
                port,
                user,
                key_path,
            )?
            .arch
        }
    };
    let version = resolve_engine_version(engine_version.as_deref())?;
    on_event(&DockerAutoInstallProgress {
        stage: "download".to_string(),
        message: format!("正在准备 Docker {version}（{arch}）离线包"),
        downloaded: 0,
        total: 0,
    });
    let archive = prepare_bundle(app, &arch, &version, &on_event)?;
    let size = archive_size(&archive);
    on_event(&DockerAutoInstallProgress {
        stage: "done".to_string(),
        message: "离线包已准备完成".to_string(),
        downloaded: size,
        total: size,
    });
    Ok(DockerPredownloadResult {
        arch,
        version,
        path: archive.to_string_lossy().to_string(),
        size_bytes: size,
    })
}

#[tauri::command]
pub async fn install_docker_engine_auto(
    app: tauri::AppHandle,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    key_path: Option<String>,
    media_dir: Option<String>,
    arch: Option<String>,
    engine_version: Option<String>,
    sudo_password: Option<String>,
    on_event: Channel<DockerAutoInstallProgress>,
) -> Result<DockerAutoInstallResult, String> {
    crate::commands::blocking::run(move || {
        let sink: ProgressSink = Arc::new(move |progress: &DockerAutoInstallProgress| {
            let _ = on_event.send(progress.clone());
        });
        install_docker_engine_auto_blocking(
            &app,
            host,
            port,
            user,
            key_path,
            media_dir,
            arch,
            engine_version,
            sudo_password,
            sink,
        )
    })
    .await
}

pub(crate) fn install_docker_engine_auto_blocking(
    app: &tauri::AppHandle,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    key_path: Option<String>,
    media_dir: Option<String>,
    arch: Option<String>,
    engine_version: Option<String>,
    sudo_password: Option<String>,
    on_event: ProgressSink,
) -> Result<DockerAutoInstallResult, String> {
    let remote = host
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    on_event(&DockerAutoInstallProgress {
        stage: "detect".to_string(),
        message: "正在检测目标主机架构".to_string(),
        downloaded: 0,
        total: 0,
    });
    // 远程探测一次拿到架构与可写目录，避免非 root 用户上传到无权限的位置。
    let target = detect_target(remote, port, user.clone(), key_path.clone())?;
    let chosen = arch
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let arch = resolve_requested_arch(chosen, &target.arch)?;
    if chosen.is_some() && arch != target.arch {
        return Err(format!(
            "所选离线包架构 {arch} 与目标主机 {} 不一致，请选择对应架构",
            target.arch
        ));
    }
    let remote_media_dir = target.media_dir;
    let version = resolve_engine_version(engine_version.as_deref())?;

    let archive = prepare_bundle(app, &arch, &version, &on_event)?;

    match remote {
        Some(address) => {
            let port = port.unwrap_or(22);
            let user = user.clone().unwrap_or_else(|| "root".to_string());
            on_event(&DockerAutoInstallProgress {
                stage: "upload".to_string(),
                message: "正在上传离线包到目标主机".to_string(),
                downloaded: 0,
                total: archive_size(&archive),
            });
            let directory = upload_docker_bundle_with_progress(
                address.to_string(),
                port,
                user.clone(),
                key_path.clone(),
                archive.to_string_lossy().to_string(),
                resolve_media_dir(media_dir.as_deref(), &remote_media_dir),
                Some(Box::new({
                    let sink = Arc::clone(&on_event);
                    let total = archive_size(&archive);
                    move |sent: u64| {
                        sink(&DockerAutoInstallProgress {
                            stage: "upload".to_string(),
                            message: "正在上传离线包到目标主机".to_string(),
                            downloaded: sent,
                            total,
                        });
                    }
                })),
            )?;
            on_event(&DockerAutoInstallProgress {
                stage: "install".to_string(),
                message: "正在目标主机安装 Docker 与 Compose".to_string(),
                downloaded: 0,
                total: 0,
            });
            let resolved_sudo = sudo_password
                .filter(|value| !value.is_empty())
                .or_else(|| super::connections::saved_password_for_remote(app, address, port, &user));
            let result = crate::commands::remote_ssh::install_remote_docker_engine_with_sudo_blocking(
                address.to_string(),
                port,
                user,
                key_path,
                directory.trim_end_matches("/docker-engine").to_string(),
                resolved_sudo,
            )?;
            finish(result, arch, &on_event)
        }
        None => {
            on_event(&DockerAutoInstallProgress {
                stage: "install".to_string(),
                message: "正在本机安装 Docker 与 Compose".to_string(),
                downloaded: 0,
                total: 0,
            });
            let result =
                crate::commands::docker_engine::install_offline_docker_engine_with_sudo_blocking(
                    archive.to_string_lossy().to_string(),
                    sudo_password,
                )?;
            finish(result, arch, &on_event)
        }
    }
}

fn finish(
    result: DockerInstallResult,
    arch: String,
    on_event: &ProgressSink,
) -> Result<DockerAutoInstallResult, String> {
    on_event(&DockerAutoInstallProgress {
        stage: "done".to_string(),
        message: if result.success {
            "安装完成".to_string()
        } else {
            result
                .error_message
                .clone()
                .unwrap_or_else(|| "安装未完成".to_string())
        },
        downloaded: 0,
        total: 0,
    });
    Ok(DockerAutoInstallResult {
        success: result.success,
        arch,
        steps: result.steps,
        docker_version: result.docker_version,
        error_message: result.error_message,
    })
}

struct RemoteProbe {
    arch: String,
    media_dir: String,
}

/// 确定安装目标：远程主机走 SSH 探测，本机直接取当前架构。
fn detect_target(
    remote: Option<&str>,
    port: Option<u16>,
    user: Option<String>,
    key_path: Option<String>,
) -> Result<RemoteProbe, String> {
    match remote {
        Some(address) => probe_remote(
            address,
            port.unwrap_or(22),
            user.as_deref().unwrap_or("root"),
            key_path,
        ),
        None => {
            let arch = normalize_arch(std::env::consts::ARCH).ok_or_else(|| {
                format!(
                    "当前系统架构 {} 不在支持范围，仅提供 x86_64 与 aarch64 安装包",
                    std::env::consts::ARCH
                )
            })?;
            Ok(RemoteProbe {
                arch,
                media_dir: String::new(),
            })
        }
    }
}

/// 一次 SSH 探测拿到架构与可写的介质目录。
fn probe_remote(
    host: &str,
    port: u16,
    user: &str,
    key_path: Option<String>,
) -> Result<RemoteProbe, String> {
    let key = crate::commands::remote_ssh::resolve_existing_key(key_path, host)?;
    let output = crate::commands::remote_ssh::run_ssh_script(
        host,
        port,
        user,
        key.as_deref(),
        probe_script(),
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(crate::commands::remote_ssh::explain_ssh_failure(
            &stderr,
            key.as_deref(),
        ));
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let value = raw
        .lines()
        .find_map(|line| line.trim().strip_prefix("ARCH="))
        .unwrap_or("")
        .trim()
        .to_string();
    let arch = normalize_arch(&value).ok_or_else(|| {
        format!("目标主机架构 {value} 不在支持范围，仅提供 x86_64 与 aarch64 安装包")
    })?;
    let media_dir = raw
        .lines()
        .find_map(|line| line.trim().strip_prefix("MEDIA_DIR="))
        .map(|value| value.trim().to_string())
        .filter(|value| value.starts_with('/'))
        .unwrap_or_else(|| REMOTE_MEDIA_DIR.to_string());
    Ok(RemoteProbe { arch, media_dir })
}

fn probe_script() -> &'static str {
    "echo \"ARCH=$(uname -m 2>/dev/null || echo unknown)\"\n\
     if [ \"$(id -u)\" = 0 ]; then\n\
     echo \"MEDIA_DIR=/opt/deploy-media\"\n\
     else\n\
     echo \"MEDIA_DIR=$HOME/deploy-media\"\n\
     fi\n"
}

pub(crate) fn normalize_arch(raw: &str) -> Option<String> {
    match raw.trim().to_lowercase().as_str() {
        "x86_64" | "amd64" => Some("x86_64".to_string()),
        "aarch64" | "arm64" => Some("aarch64".to_string()),
        _ => None,
    }
}

/// 选中版本优先，未选择时使用默认版本。
fn resolve_engine_version(chosen: Option<&str>) -> Result<String, String> {
    let value = chosen.map(str::trim).filter(|value| !value.is_empty());
    let version = value.unwrap_or(ENGINE_VERSION);
    let valid = version.len() <= 32
        && version.split('.').count() >= 2
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()));
    if !valid {
        return Err(format!("所选 Docker 版本 {version} 无效，请重新选择"));
    }
    Ok(version.to_string())
}

/// 界面可选架构优先，未选择时沿用目标主机架构。
fn resolve_requested_arch(chosen: Option<&str>, fallback: &str) -> Result<String, String> {
    match chosen.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => normalize_arch(value).ok_or_else(|| {
            format!("所选架构 {value} 不在支持范围，仅提供 x86_64 与 aarch64 离线包")
        }),
        None if !fallback.is_empty() => Ok(fallback.to_string()),
        None => Err("无法确定目标架构，请选择离线包架构".to_string()),
    }
}

/// 复用本机已生成的离线包，缺失或不完整时重新下载。
fn prepare_bundle(
    app: &tauri::AppHandle,
    arch: &str,
    version: &str,
    on_event: &ProgressSink,
) -> Result<PathBuf, String> {
    let directory = bundle_cache_dir_for_app(app)?;
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("无法创建离线包缓存目录：{error}"))?;
    if let Some(existing) = find_existing_bundle_path(&directory, arch, version) {
        on_event(&DockerAutoInstallProgress {
            stage: "download".to_string(),
            message: "已找到本机缓存的离线包".to_string(),
            downloaded: archive_size(&existing),
            total: archive_size(&existing),
        });
        return Ok(existing);
    }
    let archive = bundle_cache_path_for_app(app, arch, version)?;
    let _ = std::fs::remove_file(&archive);
    on_event(&DockerAutoInstallProgress {
        stage: "download".to_string(),
        message: format!("正在下载 Docker {version} 与 Compose {COMPOSE_VERSION}"),
        downloaded: 0,
        total: 0,
    });
    let sink = Arc::clone(on_event);
    let progress_sink = move |progress: &DockerBundleProgress| {
        let message = match progress.part.as_str() {
            "compose" => "正在下载 Docker Compose".to_string(),
            "engine" => "正在下载 Docker 引擎".to_string(),
            _ => "正在准备离线包".to_string(),
        };
        sink(&DockerAutoInstallProgress {
            stage: "download".to_string(),
            message,
            downloaded: progress.downloaded,
            total: progress.total,
        })
    };
    let result = download_docker_bundle_blocking(
        arch.to_string(),
        version.to_string(),
        archive.to_string_lossy().to_string(),
        &progress_sink,
    )
    .map_err(|error| format!("{error}（本机离线时，请在有网络的环境先点「提前下载」）"))?;
    Ok(PathBuf::from(result.path))
}

fn archive_size(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

/// 远程介质目录必须是绝对路径；未填写时使用目标机探测到的可写目录。
fn resolve_media_dir(raw: Option<&str>, fallback: &str) -> String {
    let trimmed = raw.unwrap_or("").trim().trim_end_matches('/');
    if trimmed.is_empty() || !trimmed.starts_with('/') || trimmed.contains(['\0', '\n', '\r']) {
        let probed = fallback.trim().trim_end_matches('/');
        return if probed.starts_with('/') {
            probed.to_string()
        } else {
            REMOTE_MEDIA_DIR.to_string()
        };
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_requested_arch_with_aliases() {
        assert_eq!(
            resolve_requested_arch(Some("AMD64"), "aarch64").unwrap(),
            "x86_64"
        );
        assert_eq!(
            resolve_requested_arch(Some(" "), "aarch64").unwrap(),
            "aarch64"
        );
        assert_eq!(resolve_requested_arch(None, "aarch64").unwrap(), "aarch64");
        assert!(resolve_requested_arch(Some("mips64"), "x86_64").is_err());
        assert!(resolve_requested_arch(None, "").is_err());
    }

    #[test]
    fn detects_local_architecture_without_network() {
        let probe = detect_target(None, None, None, None).unwrap();
        assert_eq!(
            Some(probe.arch.as_str()),
            normalize_arch(std::env::consts::ARCH).as_deref()
        );
        assert!(probe.media_dir.is_empty());
    }

    #[test]
    fn normalizes_reported_architectures() {
        assert_eq!(normalize_arch("x86_64").as_deref(), Some("x86_64"));
        assert_eq!(normalize_arch("AMD64").as_deref(), Some("x86_64"));
        assert_eq!(normalize_arch("aarch64").as_deref(), Some("aarch64"));
        assert_eq!(normalize_arch("arm64").as_deref(), Some("aarch64"));
        assert_eq!(normalize_arch("loongarch64"), None);
    }

    #[test]
    fn falls_back_to_fixed_remote_media_directory() {
        assert_eq!(resolve_media_dir(None, ""), REMOTE_MEDIA_DIR);
        assert_eq!(resolve_media_dir(Some("  "), ""), REMOTE_MEDIA_DIR);
        assert_eq!(
            resolve_media_dir(Some("relative/dir"), ""),
            REMOTE_MEDIA_DIR
        );
        assert_eq!(resolve_media_dir(Some("/home/docker/"), ""), "/home/docker");
        assert_eq!(
            resolve_media_dir(None, "/home/deploy/deploy-media"),
            "/home/deploy/deploy-media"
        );
    }

    #[test]
    fn probe_script_reports_arch_and_writable_directory() {
        let script = probe_script();
        assert!(script.contains("ARCH=$(uname -m"));
        assert!(script.contains("MEDIA_DIR=/opt/deploy-media"));
        assert!(script.contains("MEDIA_DIR=$HOME/deploy-media"));
        for line in script.lines() {
            assert!(!line.starts_with(' '), "探测脚本不应带缩进：{line}");
        }
    }
}
