use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager};

use crate::core::process;

use super::docker_setup::docker_command;
use super::registry_sources::{reference_from_source, source_access, source_credentials};

const SETTINGS_FILE: &str = "image-library-settings.json";
const MANIFEST_FILE: &str = "images.json";
const DEFAULT_DIR_NAME: &str = "deploy-cabin";
const LEGACY_DIR_NAMES: &[&str] = &["部署舱", "离线部署助手"];
const DEFAULT_PACKAGE_DIR: &str = "images";
const LEGACY_PACKAGE_DIR: &str = "离线镜像包";
const DEFAULT_DOCKER_BUNDLE_DIR: &str = "docker-bundles";
const LEGACY_DOCKER_BUNDLE_DIR: &str = "Docker环境离线包";
const DEFAULT_ARTIFACT_DIR: &str = "artifacts";
const LEGACY_ARTIFACT_DIR: &str = "制品交付包";
const DEFAULT_MEDIA_DIR: &str = "deploy-cabin-media";
const LEGACY_MEDIA_DIR: &str = "部署舱介质";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageLibrarySettings {
    pub offline_dir: String,
    pub default_dir: String,
    pub docker_bundle_dir: String,
    pub artifact_dir: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ImageLibrarySettingsFile {
    offline_dir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDockerImage {
    pub reference: String,
    pub repository: String,
    pub tag: String,
    pub id: String,
    pub digest: String,
    pub size_bytes: u64,
    pub size_text: String,
    pub architecture: String,
    pub created_text: String,
    pub exportable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflinePackageInfo {
    pub name: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub image_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflinePackageScan {
    pub offline_dir: String,
    pub exists: bool,
    pub files: Vec<OfflinePackageInfo>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationResult {
    pub target: String,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageExportResult {
    pub reference: String,
    pub file_name: String,
    pub path: String,
    pub size_bytes: u64,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageLibraryProgress {
    pub phase: String,
    pub current: usize,
    pub total: usize,
    pub reference: String,
    pub percent: usize,
    pub message: String,
    pub finished: bool,
}

#[tauri::command]
pub fn get_image_library_settings(app: AppHandle) -> Result<ImageLibrarySettings, String> {
    let offline_dir = effective_offline_dir(&app);
    Ok(ImageLibrarySettings {
        docker_bundle_dir: resolve_docker_bundle_dir_from_offline_dir(&offline_dir)
            .display()
            .to_string(),
        artifact_dir: resolve_artifact_dir_from_offline_dir(&offline_dir)
            .display()
            .to_string(),
        offline_dir: offline_dir.display().to_string(),
        default_dir: default_offline_dir(&app).display().to_string(),
    })
}

#[tauri::command]
pub fn save_image_library_settings(
    app: AppHandle,
    offline_dir: String,
) -> Result<ImageLibrarySettings, String> {
    let dir = normalize_offline_dir(&offline_dir)?;
    let settings = ImageLibrarySettingsFile {
        offline_dir: dir.display().to_string(),
    };
    let path = settings_path(&app)?;
    crate::core::json_store::save(
        &path,
        &settings,
        "离线包目录",
        crate::core::atomic_file::FilePermission::Default,
    )?;

    Ok(ImageLibrarySettings {
        docker_bundle_dir: resolve_docker_bundle_dir_from_offline_dir(&dir)
            .display()
            .to_string(),
        artifact_dir: resolve_artifact_dir_from_offline_dir(&dir)
            .display()
            .to_string(),
        offline_dir: dir.display().to_string(),
        default_dir: default_offline_dir(&app).display().to_string(),
    })
}

#[tauri::command]
pub async fn list_local_docker_images() -> Result<Vec<LocalDockerImage>, String> {
    crate::commands::blocking::run(move || list_local_docker_images_blocking()).await
}

pub(crate) fn list_local_docker_images_blocking() -> Result<Vec<LocalDockerImage>, String> {
    let output = super::docker_setup::docker_command()
        .args(["image", "ls", "--no-trunc", "--format", "{{json .}}"])
        .output()
        .map_err(docker_command_error)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(docker_failure(&stderr));
    }

    let mut images = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(image) = parse_docker_image_line(line) {
            images.push(image);
        }
    }

    let ids: Vec<String> = images.iter().map(|image| image.id.clone()).collect();
    let architectures = docker_image_architectures(&ids);
    for image in &mut images {
        image.architecture = architectures.get(&image.id).cloned().unwrap_or_default();
    }
    Ok(images)
}

/// 读取镜像所属的平台架构；属于补充信息，查询失败时不影响镜像列表。
fn docker_image_architectures(ids: &[String]) -> HashMap<String, String> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let mut command = super::docker_setup::docker_command();
    command.args([
        "image",
        "inspect",
        "--format",
        "{{.Id}}\t{{.Os}}/{{.Architecture}}",
    ]);
    command.args(ids);
    let Ok(output) = command.output() else {
        return HashMap::new();
    };
    if !output.status.success() {
        return HashMap::new();
    }
    parse_docker_image_architectures(&String::from_utf8_lossy(&output.stdout))
}

fn parse_docker_image_architectures(output: &str) -> HashMap<String, String> {
    let mut architectures = HashMap::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((id, platform)) = line.split_once('\t') else {
            continue;
        };
        let id = id.trim();
        let platform = platform.trim();
        if id.is_empty() || platform.is_empty() || platform == "/" {
            continue;
        }
        architectures.insert(id.to_string(), platform.to_string());
    }
    architectures
}

fn parse_docker_image_line(line: &str) -> Option<LocalDockerImage> {
    let value = serde_json::from_str::<Value>(line).ok()?;
    let repository = value
        .get("Repository")
        .and_then(Value::as_str)
        .unwrap_or("<none>")
        .to_string();
    let tag = value
        .get("Tag")
        .and_then(Value::as_str)
        .unwrap_or("<none>")
        .to_string();
    let id = value
        .get("ID")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let digest = value
        .get("Digest")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let size_text = value
        .get("Size")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let created_text = value
        .get("CreatedAt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let untagged = repository == "<none>" || tag == "<none>";
    let reference = if untagged {
        id.clone()
    } else {
        format!("{repository}:{tag}")
    };
    if reference.is_empty() {
        return None;
    }
    Some(LocalDockerImage {
        reference,
        repository,
        tag,
        id,
        digest,
        size_bytes: parse_docker_size(&size_text),
        size_text,
        architecture: String::new(),
        created_text,
        exportable: !untagged,
    })
}

#[tauri::command]
pub async fn pull_local_docker_image(
    window: tauri::Window,
    app: AppHandle,
    reference: String,
    username: Option<String>,
    password: Option<String>,
    registry_source_id: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let access = source_access(&app, registry_source_id.as_deref())?;
        let (reference, username, password) = if let Some(access) = access {
            let reference = reference_from_source(&access.source, &reference)?;
            let (username, password) = source_credentials(access, password)?;
            (reference, username, password)
        } else {
            (reference, username, password)
        };
        let reference = validate_pull_reference(&reference)?;
        let username = username.unwrap_or_default();
        let username = username.trim().to_string();
        let password = password.unwrap_or_default();
        let mut temp_config = None;
        if !username.is_empty() {
            if password.is_empty() {
                return Err("已填写仓库用户名，请同时填写密码".to_string());
            }
            let registry = registry_for_reference(&reference);
            let config = TempDockerConfig::create()?;
            emit_progress(
                &window,
                "pull",
                0,
                1,
                &reference,
                5,
                "正在登录镜像仓库",
                false,
            );
            login_docker(&registry, &username, &password, &config.path)?;
            temp_config = Some(config);
        } else if !password.is_empty() {
            return Err("已填写仓库密码，请同时填写仓库用户名".to_string());
        }

        emit_progress(&window, "pull", 1, 1, &reference, 20, "正在拉取镜像", false);
        let mut command = docker_command();
        command.args(["pull", &reference]);
        if let Some(config) = &temp_config {
            command.env("DOCKER_CONFIG", &config.path);
        }
        let output = command.output().map_err(docker_command_error)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(docker_failure(&redact_secret(&stderr, &password)));
        }

        let message = redact_secret(&compact_docker_output(&output.stdout, &output.stderr), &password);
        emit_progress(
            &window,
            "pull",
            1,
            1,
            &reference,
            100,
            "镜像拉取完成",
            false,
        );
        Ok(if message.is_empty() {
            format!("已拉取 {reference}")
        } else {
            message
        })
    })
    .await
    .map_err(|e| format!("拉取镜像任务失败：{e}"))?
}

#[tauri::command]
pub async fn import_offline_packages(
    window: tauri::Window,
    app: AppHandle,
    files: Vec<String>,
) -> Result<Vec<OperationResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if files.is_empty() {
            return Err("请选择要导入的离线包".to_string());
        }
        let dir = effective_offline_dir(&app);
        let total = files.len();
        let mut results = Vec::with_capacity(total);

        for (index, raw) in files.iter().enumerate() {
            let name = match safe_package_name(raw) {
                Ok(value) => value,
                Err(error) => {
                    results.push(OperationResult {
                        target: raw.clone(),
                        success: false,
                        message: error,
                    });
                    continue;
                }
            };
            let path = dir.join(&name);
            if !path.is_file() {
                results.push(OperationResult {
                    target: name,
                    success: false,
                    message: "文件不存在，可能已被删除".to_string(),
                });
                continue;
            }

            emit_progress(
                &window,
                "import",
                index + 1,
                total,
                &name,
                0,
                &format!("正在导入 {name}"),
                false,
            );
            let output = super::docker_setup::docker_command()
                .arg("load")
                .arg("-i")
                .arg(crate::core::path_guard::docker_path(&path))
                .output();
            let result = match output {
                Ok(output) if output.status.success() => {
                    let message = compact_docker_output(&output.stdout, &output.stderr);
                    OperationResult {
                        target: name.clone(),
                        success: true,
                        message: if message.is_empty() {
                            "已导入".to_string()
                        } else {
                            message
                        },
                    }
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    OperationResult {
                        target: name.clone(),
                        success: false,
                        message: docker_failure(&stderr),
                    }
                }
                Err(error) => OperationResult {
                    target: name.clone(),
                    success: false,
                    message: docker_command_error(error),
                },
            };
            results.push(result);
            emit_progress(
                &window,
                "import",
                index + 1,
                total,
                &name,
                100,
                &format!("{name} 处理完成"),
                false,
            );
        }
        emit_progress(
            &window,
            "done",
            total,
            total,
            "ALL",
            100,
            "离线包导入完成",
            true,
        );
        Ok(results)
    })
    .await
    .map_err(|e| format!("导入离线包任务失败：{e}"))?
}

#[tauri::command]
pub async fn remove_local_docker_images(
    window: tauri::Window,
    references: Vec<String>,
) -> Result<Vec<OperationResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if references.is_empty() {
            return Err("请选择要删除的镜像".to_string());
        }
        let total = references.len();
        let mut results = Vec::with_capacity(total);
        for (index, raw) in references.iter().enumerate() {
            let reference = match validate_reference(raw) {
                Ok(value) => value,
                Err(error) => {
                    results.push(OperationResult {
                        target: raw.clone(),
                        success: false,
                        message: error,
                    });
                    continue;
                }
            };
            emit_progress(
                &window,
                "delete",
                index + 1,
                total,
                &reference,
                0,
                &format!("正在删除 {reference}"),
                false,
            );
            let result =
                match super::docker_setup::docker_command().args(["rmi", &reference]).output() {
                Ok(output) if output.status.success() => OperationResult {
                    target: reference.clone(),
                    success: true,
                    message: "已删除".to_string(),
                },
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let mut message = docker_failure(&stderr);
                    if message.contains("image is being used by") || message.contains("container") {
                        message = format!("{message}（该镜像仍被容器使用，需先移除相关容器）");
                    }
                    OperationResult {
                        target: reference.clone(),
                        success: false,
                        message,
                    }
                }
                Err(error) => OperationResult {
                    target: reference.clone(),
                    success: false,
                    message: docker_command_error(error),
                },
            };
            results.push(result);
            emit_progress(
                &window,
                "delete",
                index + 1,
                total,
                &reference,
                100,
                &format!("{reference} 处理完成"),
                false,
            );
        }
        emit_progress(
            &window,
            "done",
            total,
            total,
            "ALL",
            100,
            "镜像删除完成",
            true,
        );
        Ok(results)
    })
    .await
    .map_err(|e| format!("删除镜像任务失败：{e}"))?
}

#[tauri::command]
pub async fn export_local_docker_images(
    window: tauri::Window,
    app: AppHandle,
    references: Vec<String>,
) -> Result<Vec<ImageExportResult>, String> {
    tauri::async_runtime::spawn_blocking(move || export_images_blocking(&window, &app, references))
        .await
        .map_err(|e| format!("导出离线包任务失败：{e}"))?
}

#[tauri::command]
pub async fn scan_offline_packages(app: AppHandle) -> Result<OfflinePackageScan, String> {
    crate::commands::blocking::run(move || scan_offline_packages_blocking(app)).await
}

pub(crate) fn scan_offline_packages_blocking(app: AppHandle) -> Result<OfflinePackageScan, String> {
    scan_offline_dir(&effective_offline_dir(&app))
}

#[tauri::command]
pub async fn remove_offline_packages(
    app: AppHandle,
    files: Vec<String>,
) -> Result<Vec<OperationResult>, String> {
    crate::commands::blocking::run(move || remove_offline_packages_blocking(app, files)).await
}

pub(crate) fn remove_offline_packages_blocking(
    app: AppHandle,
    files: Vec<String>,
) -> Result<Vec<OperationResult>, String> {
    if files.is_empty() {
        return Err("请选择要删除的离线包".to_string());
    }
    let dir = effective_offline_dir(&app);
    let mut results = Vec::with_capacity(files.len());
    let mut removed = HashSet::new();

    for raw in files {
        let name = match safe_package_name(&raw) {
            Ok(value) => value,
            Err(error) => {
                results.push(OperationResult {
                    target: raw,
                    success: false,
                    message: error,
                });
                continue;
            }
        };
        let path = dir.join(&name);
        match fs::remove_file(&path) {
            Ok(()) => {
                removed.insert(name.clone());
                results.push(OperationResult {
                    target: name,
                    success: true,
                    message: "已删除".to_string(),
                });
            }
            Err(error) => {
                let message = if error.kind() == ErrorKind::NotFound {
                    "文件不存在，可能已被删除".to_string()
                } else {
                    format!("删除失败：{error}")
                };
                results.push(OperationResult {
                    target: name,
                    success: false,
                    message,
                });
            }
        }
    }

    if !removed.is_empty() {
        remove_manifest_entries(&dir, &removed);
    }
    Ok(results)
}

fn default_offline_dir(app: &AppHandle) -> PathBuf {
    let base = app
        .path()
        .document_dir()
        .ok()
        .filter(|path| path.is_absolute())
        .or_else(dirs::document_dir)
        .or_else(|| dirs::home_dir().map(|home| home.join("Documents")))
        .unwrap_or_else(|| PathBuf::from("."));
    resolve_default_offline_dir(&base)
}

fn copy_dir_no_symlinks(src: &Path, dest: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dest)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_dir_no_symlinks(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else if meta.is_file() {
        fs::copy(src, dest)?;
        Ok(())
    } else {
        Ok(())
    }
}

fn move_dir_contents(src: &Path, dst: &Path) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

    if src == dst || dst.starts_with(src) || !src.is_dir() {
        return true;
    }
    if !dst.exists() {
        if let Some(parent) = dst.parent() {
            if fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        if fs::rename(src, dst).is_ok() {
            return true;
        }
    }
    if fs::create_dir_all(dst).is_err() {
        return false;
    }
    let Ok(entries) = fs::read_dir(src) else {
        return false;
    };
    let mut all_ok = true;
    for entry in entries.flatten() {
        let from = entry.path();
        let Ok(meta) = fs::symlink_metadata(&from) else {
            all_ok = false;
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if name.to_string_lossy() == ".DS_Store" {
            let _ = fs::remove_file(&from);
            continue;
        }
        let to = dst.join(&name);
        if to.exists() {
            if meta.is_dir()
                && fs::symlink_metadata(&to)
                    .map(|m| m.is_dir())
                    .unwrap_or(false)
            {
                if !move_dir_contents(&from, &to) {
                    all_ok = false;
                }
            }
            continue;
        }
        if fs::rename(&from, &to).is_ok() {
            continue;
        }
        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let staging = dst.join(format!(
            ".migrating-{}-{}-{}",
            name.to_string_lossy(),
            std::process::id(),
            seq
        ));
        if meta.is_dir() {
            let _ = fs::remove_dir_all(&staging);
            if copy_dir_no_symlinks(&from, &staging).is_ok() && fs::rename(&staging, &to).is_ok() {
                let _ = fs::remove_dir_all(&from);
            } else {
                let _ = fs::remove_dir_all(&staging);
                all_ok = false;
            }
        } else if meta.is_file() {
            let _ = fs::remove_file(&staging);
            if fs::copy(&from, &staging).is_ok() && fs::rename(&staging, &to).is_ok() {
                let _ = fs::remove_file(&from);
            } else {
                let _ = fs::remove_file(&staging);
                all_ok = false;
            }
        }
    }
    let _ = fs::remove_dir(src);
    all_ok
}

fn migrate_legacy_root_dir(legacy_root: &Path, new_root: &Path) -> bool {
    use std::sync::{Mutex, OnceLock};
    static MIGRATE_ROOT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = MIGRATE_ROOT_LOCK.get_or_init(|| Mutex::new(())).lock();

    if legacy_root == new_root || new_root.starts_with(legacy_root) || !legacy_root.is_dir() {
        return true;
    }
    let mappings = [
        (LEGACY_PACKAGE_DIR, DEFAULT_PACKAGE_DIR),
        (LEGACY_DOCKER_BUNDLE_DIR, DEFAULT_DOCKER_BUNDLE_DIR),
        (LEGACY_ARTIFACT_DIR, DEFAULT_ARTIFACT_DIR),
        (LEGACY_MEDIA_DIR, DEFAULT_MEDIA_DIR),
    ];
    let mut all_ok = true;
    for (old_sub, new_sub) in mappings {
        let src = legacy_root.join(old_sub);
        if src.is_dir() && !move_dir_contents(&src, &new_root.join(new_sub)) {
            all_ok = false;
        }
    }
    // 清理旧根目录中残留的 .DS_Store，若已为空则移除旧目录。
    let _ = fs::remove_file(legacy_root.join(".DS_Store"));
    let _ = fs::remove_dir(legacy_root);
    all_ok
}

fn migrate_saved_offline_dir(saved: &Path, config_root: Option<&Path>) -> PathBuf {
    let is_legacy_leaf = saved
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == LEGACY_PACKAGE_DIR);
    if !is_legacy_leaf {
        return saved.to_path_buf();
    }
    let Some(legacy_root) = saved.parent() else {
        return saved.to_path_buf();
    };
    let is_legacy_root = legacy_root
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| LEGACY_DIR_NAMES.contains(&name));
    if !is_legacy_root {
        return saved.to_path_buf();
    }
    let Some(base) = legacy_root.parent() else {
        return saved.to_path_buf();
    };
    let new_root = base.join(DEFAULT_DIR_NAME);
    let ok = migrate_legacy_root_dir(legacy_root, &new_root);
    let migrated = new_root.join(DEFAULT_PACKAGE_DIR);
    if !ok && saved.is_dir() && !migrated.is_dir() {
        return saved.to_path_buf();
    }
    if let Some(cfg_root) = config_root {
        let updated = ImageLibrarySettingsFile {
            offline_dir: migrated.to_string_lossy().to_string(),
        };
        let _ = crate::core::json_store::save(
            &cfg_root.join(SETTINGS_FILE),
            &updated,
            "离线包目录设置",
            crate::core::atomic_file::FilePermission::Default,
        );
    }
    migrated
}

/// 优先使用英文默认目录；升级用户已有旧中文目录时自动迁移到英文目录结构。
fn resolve_default_offline_dir(base: &Path) -> PathBuf {
    let new_root = base.join(DEFAULT_DIR_NAME);
    let preferred = new_root.join(DEFAULT_PACKAGE_DIR);
    for legacy_name in LEGACY_DIR_NAMES {
        let legacy_root = base.join(legacy_name);
        if legacy_root.is_dir() {
            migrate_legacy_root_dir(&legacy_root, &new_root);
        }
    }
    preferred
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(crate::core::config::app_config_dir(app)?.join(SETTINGS_FILE))
}

fn read_settings(app: &AppHandle) -> ImageLibrarySettingsFile {
    let Ok(path) = settings_path(app) else {
        return ImageLibrarySettingsFile::default();
    };
    match crate::core::json_store::load::<ImageLibrarySettingsFile>(&path, "离线包目录设置") {
        Ok(settings) => settings.unwrap_or_default(),
        Err(error) => {
            log::warn!("{error}");
            ImageLibrarySettingsFile::default()
        }
    }
}

pub(crate) fn effective_offline_dir(app: &AppHandle) -> PathBuf {
    let settings = read_settings(app);
    let saved = settings.offline_dir.trim();
    if saved.is_empty() {
        default_offline_dir(app)
    } else {
        let cfg_root = crate::core::config::app_config_dir(app).ok();
        migrate_saved_offline_dir(&absolute_path(saved), cfg_root.as_deref())
    }
}

fn is_package_leaf(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case(DEFAULT_PACKAGE_DIR) || name == LEGACY_PACKAGE_DIR
        })
}

/// Docker 环境离线包与离线镜像包统一放在同一离线根目录下。
pub(crate) fn resolve_docker_bundle_dir_from_offline_dir(offline_dir: &Path) -> PathBuf {
    if is_package_leaf(offline_dir) {
        if let Some(parent) = offline_dir.parent() {
            return parent.join(DEFAULT_DOCKER_BUNDLE_DIR);
        }
    }
    offline_dir.join(DEFAULT_DOCKER_BUNDLE_DIR)
}

pub(crate) fn effective_docker_bundle_dir(app: &AppHandle) -> PathBuf {
    resolve_docker_bundle_dir_from_offline_dir(&effective_offline_dir(app))
}

/// 制品交付包与离线镜像包、Docker 环境离线包统一放在同一离线根目录下。
pub(crate) fn resolve_artifact_dir_from_offline_dir(offline_dir: &Path) -> PathBuf {
    if is_package_leaf(offline_dir) {
        if let Some(parent) = offline_dir.parent() {
            return parent.join(DEFAULT_ARTIFACT_DIR);
        }
    }
    offline_dir.join(DEFAULT_ARTIFACT_DIR)
}

#[cfg(not(test))]
pub(crate) fn effective_artifact_dir_at(config_root: &Path) -> PathBuf {
    let settings = crate::core::json_store::load::<ImageLibrarySettingsFile>(
        &config_root.join(SETTINGS_FILE),
        "离线包目录设置",
    )
    .ok()
    .flatten()
    .unwrap_or_default();
    let saved = settings.offline_dir.trim();
    let offline_dir = if saved.is_empty() {
        let base = dirs::document_dir()
            .or_else(|| dirs::home_dir().map(|home| home.join("Documents")))
            .unwrap_or_else(|| PathBuf::from("."));
        resolve_default_offline_dir(&base)
    } else {
        migrate_saved_offline_dir(&absolute_path(saved), Some(config_root))
    };
    resolve_artifact_dir_from_offline_dir(&offline_dir)
}

fn normalize_offline_dir(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请填写离线包保存目录".to_string());
    }
    let path = absolute_path(trimmed);
    fs::create_dir_all(&path)
        .map_err(|e| format!("创建离线包目录失败：{}（{e}）", path.display()))?;
    if !path.is_dir() {
        return Err(format!("离线包保存目录不是文件夹：{}", path.display()));
    }
    Ok(path)
}

fn absolute_path(raw: &str) -> PathBuf {
    let path = expand_path(raw);
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

fn expand_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn docker_command_error(error: std::io::Error) -> String {
    if error.kind() == ErrorKind::NotFound {
        "未找到 Docker 命令，请确认已安装并启动 Docker。".to_string()
    } else {
        format!("启动 Docker 命令失败：{error}")
    }
}

pub(super) fn docker_failure(stderr: &str) -> String {
    let text = stderr.trim();
    if text.is_empty() {
        return "Docker 命令执行失败，未返回错误信息".to_string();
    }
    if let Some(hint) = super::docker_setup::docker_failure_hint(text) {
        return hint.to_string();
    }
    format!("Docker 命令执行失败：{text}")
}

fn compact_docker_output(stdout: &[u8], stderr: &[u8]) -> String {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    )
    .replace('\r', "\n");
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn validate_reference(reference: &str) -> Result<String, String> {
    let value = reference.trim();
    if value.is_empty() {
        return Err("请填写镜像地址".to_string());
    }
    if value.starts_with('-') {
        return Err("镜像地址不能以 - 开头".to_string());
    }
    if value.len() > 512 {
        return Err("镜像地址过长".to_string());
    }
    if value
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err("镜像地址不能包含空格或控制字符".to_string());
    }
    Ok(value.to_string())
}

fn validate_pull_reference(reference: &str) -> Result<String, String> {
    let value = validate_reference(reference)?;
    let Some((repository, digest)) = value.rsplit_once("@sha256:") else {
        return Err("请使用包含 sha256 摘要的镜像地址，以固定镜像版本".to_string());
    };
    if repository.is_empty() || repository.starts_with('/') || repository.contains("..")
        || repository.contains("//") || repository.contains('@') || repository.contains("://")
        || digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("镜像地址无效，请检查仓库路径及 64 位小写 sha256 摘要".to_string());
    }
    Ok(value)
}

pub(super) fn redact_secret(text: &str, password: &str) -> String {
    if password.is_empty() { text.to_string() } else { text.replace(password, "[已隐藏]") }
}

pub(super) fn registry_for_reference(reference: &str) -> String {
    let first = reference.split('/').next().unwrap_or("");
    if reference.contains('/')
        && (first.contains('.') || first.contains(':') || first == "localhost")
    {
        first.to_string()
    } else {
        "docker.io".to_string()
    }
}

pub(super) fn login_docker(
    registry: &str,
    username: &str,
    password: &str,
    docker_config: &Path,
) -> Result<(), String> {
    let mut command = docker_command();
    command
        .args(["login", registry, "-u", username, "--password-stdin"])
        .env("DOCKER_CONFIG", docker_config);
    let output = process::run(
        command,
        process::Input::Bytes(password.as_bytes().to_vec()),
        process::Options {
            timeout: Duration::from_secs(60),
            ..Default::default()
        },
    )
    .map_err(|_| String::from("镜像源登录失败，请检查用户名、密码、网络和仓库证书"))?;
    if !output.status.success() {
        return Err(String::from(
            "镜像源登录失败，请检查用户名、密码、网络和仓库证书",
        ));
    }
    Ok(())
}

pub(super) struct TempDockerConfig {
    pub(super) path: PathBuf,
}

impl TempDockerConfig {
    pub(super) fn create() -> Result<Self, String> {
        let stamp = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "deploy-desktop-docker-config-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).map_err(|e| format!("创建临时 Docker 配置目录失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("设置临时 Docker 配置权限失败：{error}"))?;
        }
        Ok(Self { path })
    }

    pub(super) fn create_for_current_context() -> Result<Self, String> {
        let source = std::env::var_os("DOCKER_CONFIG")
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .or_else(|| {
                dirs::home_dir()
                    .map(|home| home.join(".docker"))
                    .filter(|path| path.is_dir())
            });
        Self::create_from(source.as_deref())
    }

    fn create_from(source: Option<&Path>) -> Result<Self, String> {
        let config = Self::create()?;
        if let Some(source) = source {
            copy_docker_context(source, &config.path)?;
        }
        Ok(config)
    }
}

impl Drop for TempDockerConfig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn copy_docker_context(source: &Path, target: &Path) -> Result<(), String> {
    let config_path = source.join("config.json");
    match fs::read(&config_path) {
        Ok(bytes) => {
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|_| String::from("无法读取本机 Docker 配置中的当前上下文，请检查 Docker 配置后重试"))?;
            let mut minimal = serde_json::Map::new();
            for key in ["currentContext", "HttpHeaders", "proxies"] {
                if let Some(value) = value.get(key) {
                    minimal.insert(key.to_owned(), value.clone());
                }
            }
            let content = serde_json::to_vec_pretty(&Value::Object(minimal))
                .map_err(|error| format!("准备 Docker 配置失败：{error}"))?;
            write_private_file(&target.join("config.json"), &content)?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(format!("无法读取本机 Docker 配置：{error}")),
    }
    copy_dir_if_exists(&source.join("contexts"), &target.join("contexts"))?;
    copy_dir_if_exists(&source.join("certs.d"), &target.join("certs.d"))?;
    Ok(())
}

fn write_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    fs::write(path, content).map_err(|error| format!("写入 Docker 配置失败：{error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("设置 Docker 配置权限失败：{error}"))?;
    }
    Ok(())
}

fn copy_dir_if_exists(source: &Path, target: &Path) -> Result<(), String> {
    if !source.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(target).map_err(|error| format!("创建 Docker 配置目录失败：{error}"))?;
    for entry in fs::read_dir(source).map_err(|error| format!("读取 Docker 配置目录失败：{error}"))? {
        let entry = entry.map_err(|error| format!("读取 Docker 配置目录失败：{error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读取 Docker 配置失败：{error}"))?;
        let destination = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_if_exists(&entry.path(), &destination)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &destination)
                .map_err(|error| format!("复制 Docker 配置失败：{error}"))?;
        }
    }
    Ok(())
}

fn parse_docker_size(text: &str) -> u64 {
    let value = text.trim();
    if value.is_empty() {
        return 0;
    }
    let index = value
        .find(|character: char| !(character.is_ascii_digit() || character == '.'))
        .unwrap_or(value.len());
    let number: f64 = value[..index].parse().unwrap_or(0.0);
    let unit = value[index..].trim().to_ascii_uppercase();
    let multiplier = match unit.as_str() {
        "" | "B" => 1.0,
        "KB" => 1_000.0,
        "MB" => 1_000_000.0,
        "GB" => 1_000_000_000.0,
        "TB" => 1_000_000_000_000.0,
        "PB" => 1_000_000_000_000_000.0,
        "KIB" => 1024.0,
        "MIB" => 1024.0 * 1024.0,
        "GIB" => 1024.0 * 1024.0 * 1024.0,
        "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 0.0,
    };
    (number * multiplier) as u64
}

pub(super) fn export_images_blocking(
    window: &tauri::Window,
    app: &AppHandle,
    references: Vec<String>,
) -> Result<Vec<ImageExportResult>, String> {
    if references.is_empty() {
        return Err("请选择要导出的镜像".to_string());
    }
    let mut seen = HashSet::new();
    let references: Vec<String> = references
        .into_iter()
        .map(|reference| reference.trim().to_string())
        .filter(|reference| !reference.is_empty() && seen.insert(reference.clone()))
        .collect();
    if references.is_empty() {
        return Err("请选择要导出的镜像".to_string());
    }

    let dir = effective_offline_dir(app);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("创建离线包目录失败：{}（{e}）", dir.display()))?;
    let manifest = read_manifest(&dir);
    let manifest_map = manifest_file_map(&manifest);
    let mut existing_names = existing_package_names(&dir);
    let total = references.len();
    let mut results = Vec::with_capacity(total);
    let mut exports: Vec<(String, String, Option<String>)> = Vec::new();

    for (index, raw) in references.iter().enumerate() {
        let reference = match validate_reference(raw) {
            Ok(value) => value,
            Err(error) => {
                results.push(ImageExportResult {
                    reference: raw.clone(),
                    file_name: String::new(),
                    path: String::new(),
                    size_bytes: 0,
                    success: false,
                    message: error,
                });
                continue;
            }
        };
        emit_progress(
            window,
            "export",
            index + 1,
            total,
            &reference,
            0,
            &format!("正在导出 {reference}"),
            false,
        );

        let platform = docker_image_platform(&reference);
        let file_name = unique_archive_name(
            &reference,
            platform.as_deref(),
            &manifest_map,
            &existing_names,
        );
        existing_names.insert(file_name.clone());
        let target = dir.join(&file_name);
        let temp = dir.join(format!(".{file_name}.part"));
        let _ = fs::remove_file(&temp);

        let mut command = docker_command();
        command
            .arg("save")
            .arg("--output")
            .arg(crate::core::path_guard::docker_path(&temp))
            .arg(&reference);
        let output = crate::core::process::run(
            command,
            crate::core::process::Input::Bytes(vec![]),
            crate::core::process::Options {
                timeout: std::time::Duration::from_secs(1800),
                ..Default::default()
            },
        );

        match output {
            Ok(output) if output.status.success() => {
                let _ = fs::remove_file(&target);
                if let Err(error) = fs::rename(&temp, &target) {
                    let _ = fs::remove_file(&temp);
                    results.push(ImageExportResult {
                        reference: reference.clone(),
                        file_name,
                        path: target.display().to_string(),
                        size_bytes: 0,
                        success: false,
                        message: format!("保存离线包失败：{error}"),
                    });
                    continue;
                }
                let size = fs::metadata(&target).map(|meta| meta.len()).unwrap_or(0);
                exports.push((reference.clone(), file_name.clone(), platform));
                results.push(ImageExportResult {
                    reference: reference.clone(),
                    file_name: file_name.clone(),
                    path: target.display().to_string(),
                    size_bytes: size,
                    success: true,
                    message: format!("已导出 {file_name}"),
                });
                emit_progress(
                    window,
                    "export",
                    index + 1,
                    total,
                    &reference,
                    100,
                    &format!("{file_name} 导出完成"),
                    false,
                );
            }
            Ok(output) => {
                let _ = fs::remove_file(&temp);
                let stderr = String::from_utf8_lossy(&output.stderr);
                results.push(ImageExportResult {
                    reference: reference.clone(),
                    file_name,
                    path: target.display().to_string(),
                    size_bytes: 0,
                    success: false,
                    message: docker_failure(&stderr),
                });
            }
            Err(error) => {
                let _ = fs::remove_file(&temp);
                results.push(ImageExportResult {
                    reference: reference.clone(),
                    file_name,
                    path: target.display().to_string(),
                    size_bytes: 0,
                    success: false,
                    message: error,
                });
            }
        }
    }

    if !exports.is_empty() {
        if let Err(error) = update_manifest_for_exports(&dir, &exports) {
            log::warn!(target: "image", "更新离线镜像清单失败：{error}");
        }
    }
    emit_progress(
        window,
        "done",
        total,
        total,
        "ALL",
        100,
        "离线包导出完成",
        true,
    );
    Ok(results)
}

fn existing_package_names(dir: &Path) -> HashSet<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_file() && is_image_file(&entry.path()))
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn docker_image_platform(reference: &str) -> Option<String> {
    let mut command = docker_command();
    command.args([
        "image",
        "inspect",
        "--format",
        "{{.Os}}/{{.Architecture}}",
        reference,
    ]);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let platform = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != "/")?
        .to_string();
    Some(platform)
}

pub(crate) fn platform_archive_suffix(platform: &str) -> Option<String> {
    let mut suffix = String::new();
    let mut prev_dash = false;
    for ch in platform.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            suffix.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !suffix.is_empty() {
            suffix.push('-');
            prev_dash = true;
        }
    }
    let trimmed = suffix.trim_matches('-').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn unique_archive_name(
    reference: &str,
    platform: Option<&str>,
    manifest_map: &HashMap<String, Vec<String>>,
    existing_names: &HashSet<String>,
) -> String {
    let base = archive_name_for(reference, platform);
    if !existing_names.contains(&base) {
        return base;
    }
    let same_reference = manifest_map
        .get(&base)
        .map(|images| images.len() == 1 && images[0] == reference)
        .unwrap_or(false);
    if same_reference {
        return base;
    }

    let stem = base.strip_suffix(".tar").unwrap_or(&base);
    let mut index = 2;
    loop {
        let candidate = format!("{stem}-{index}.tar");
        if !existing_names.contains(&candidate) {
            return candidate;
        }
        index += 1;
    }
}

fn archive_name_for(reference: &str, platform: Option<&str>) -> String {
    let mut safe: String = reference
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect();
    safe = safe.trim_matches('.').to_string();
    if safe.is_empty() {
        safe = "image".to_string();
    }
    if safe.chars().count() > 120 {
        safe = safe.chars().take(96).collect();
    }
    let stem = if safe.to_ascii_lowercase().ends_with(".tar") {
        safe[..safe.len() - 4].to_string()
    } else {
        safe
    };
    let platform_tag = platform.and_then(platform_archive_suffix);
    match platform_tag {
        Some(tag) if !stem.to_ascii_lowercase().ends_with(&format!("_{tag}")) => {
            format!("{stem}_{tag}.tar")
        }
        _ => format!("{stem}.tar"),
    }
}

fn read_manifest(dir: &Path) -> Value {
    let path = dir.join(MANIFEST_FILE);
    fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_else(|| json!({"schemaVersion": 1, "files": []}))
}

fn manifest_file_map(manifest: &Value) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    if let Some(files) = manifest.get("files").and_then(Value::as_array) {
        for entry in files {
            let Some(file) = entry.get("file").and_then(Value::as_str) else {
                continue;
            };
            let images = entry
                .get("images")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            map.insert(file.to_string(), images);
        }
    }
    map
}

fn update_manifest_for_exports(
    dir: &Path,
    exports: &[(String, String, Option<String>)],
) -> Result<(), String> {
    if exports.is_empty() {
        return Ok(());
    }
    let mut root = read_manifest(dir);
    if !root.is_object() {
        root = json!({});
    }
    let object = root.as_object_mut().expect("manifest should be an object");
    object.entry("schemaVersion").or_insert(json!(1));

    let exported_ref_platforms: HashMap<&str, Option<&str>> = exports
        .iter()
        .map(|(reference, _, platform)| (reference.as_str(), platform.as_deref()))
        .collect();
    let exported_files: HashSet<&str> = exports
        .iter()
        .map(|(_, file, _)| file.as_str())
        .collect();
    let files = object
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut filtered = Vec::new();

    for entry in files {
        let Some(file) = entry.get("file").and_then(Value::as_str) else {
            continue;
        };
        if exported_files.contains(file) {
            continue;
        }
        let entry_platform = entry.get("platform").and_then(Value::as_str);
        let original_images: Vec<String> = entry
            .get("images")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let remaining: Vec<String> = original_images
            .iter()
            .filter(|image| {
                match exported_ref_platforms.get(image.as_str()) {
                    None => true,
                    Some(exported_platform) => match (entry_platform, exported_platform) {
                        // 同一镜像的不同平台离线包并存，互不覆盖映射。
                        (Some(existing), Some(new_platform)) => existing != *new_platform,
                        _ => false,
                    },
                }
            })
            .cloned()
            .collect();
        if remaining.len() != original_images.len() {
            if remaining.is_empty() {
                continue;
            }
            let mut entry = entry;
            entry["images"] = json!(remaining);
            filtered.push(entry);
        } else {
            filtered.push(entry);
        }
    }

    for (reference, file, platform) in exports {
        if let Some(platform) = platform {
            filtered.push(json!({"file": file, "images": [reference], "platform": platform}));
        } else {
            filtered.push(json!({"file": file, "images": [reference]}));
        }
    }
    object.insert("files".to_string(), Value::Array(filtered));
    write_manifest(dir, &root)
}

/// 登记从外部（例如 USB 介质）导入的离线包，供部署向导匹配镜像与文件。
pub(crate) fn record_offline_package(
    dir: &Path,
    file: &str,
    images: &[String],
) -> Result<(), String> {
    let mut root = read_manifest(dir);
    if !root.is_object() {
        root = json!({});
    }
    let object = root
        .as_object_mut()
        .ok_or_else(|| String::from("镜像清单格式无效，请检查离线包目录"))?;
    object.entry("schemaVersion").or_insert(json!(1));
    let mut files: Vec<Value> = object
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    files.retain(|entry| entry.get("file").and_then(Value::as_str) != Some(file));
    if !images.is_empty() {
        files.push(json!({ "file": file, "images": images }));
    }
    object.insert("files".to_string(), Value::Array(files));
    write_manifest(dir, &root)
}

fn remove_manifest_entries(dir: &Path, names: &HashSet<String>) {
    let path = dir.join(MANIFEST_FILE);
    if !path.is_file() {
        return;
    }
    let mut root = read_manifest(dir);
    let Some(object) = root.as_object_mut() else {
        return;
    };
    let files = object
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let filtered: Vec<Value> = files
        .into_iter()
        .filter(|entry| {
            entry
                .get("file")
                .and_then(Value::as_str)
                .map(|file| !names.contains(file))
                .unwrap_or(true)
        })
        .collect();
    object.insert("files".to_string(), Value::Array(filtered));
    if let Err(error) = write_manifest(dir, &root) {
        log::warn!(target: "image", "更新离线镜像清单失败：{error}");
    }
}

fn write_manifest(dir: &Path, root: &Value) -> Result<(), String> {
    let content =
        serde_json::to_string_pretty(root).map_err(|e| format!("生成镜像清单失败：{e}"))?;
    crate::core::atomic_file::write_text_atomic(
        &dir.join(MANIFEST_FILE),
        &content,
        crate::core::atomic_file::FilePermission::Default,
    )
    .map_err(|e| format!("保存镜像清单失败：{e}"))
}

fn scan_offline_dir(dir: &Path) -> Result<OfflinePackageScan, String> {
    let manifest = read_manifest(dir);
    let manifest_map = manifest_file_map(&manifest);
    if !dir.is_dir() {
        return Ok(OfflinePackageScan {
            offline_dir: dir.display().to_string(),
            exists: false,
            files: Vec::new(),
            total_bytes: 0,
        });
    }

    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || !is_image_file(&path) {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            total_bytes += metadata.len();
            files.push(OfflinePackageInfo {
                image_refs: manifest_map.get(&name).cloned().unwrap_or_default(),
                name,
                size_bytes: metadata.len(),
                modified_ms: metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as u64)
                    .unwrap_or(0),
            });
        }
    }
    files.sort_by(|left, right| {
        right
            .modified_ms
            .cmp(&left.modified_ms)
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(OfflinePackageScan {
        offline_dir: dir.display().to_string(),
        exists: true,
        files,
        total_bytes,
    })
}

fn is_image_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name.ends_with(".tar") || name.ends_with(".tgz") || name.ends_with(".tar.gz")
}

fn safe_package_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(format!("非法的离线包文件名：{name}"));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.ends_with(".tar") && !lower.ends_with(".tgz") && !lower.ends_with(".tar.gz") {
        return Err("只能删除 .tar、.tgz 或 .tar.gz 离线包".to_string());
    }
    Ok(trimmed.to_string())
}

#[allow(clippy::too_many_arguments)]
fn emit_progress(
    window: &tauri::Window,
    phase: &str,
    current: usize,
    total: usize,
    reference: &str,
    percent: usize,
    message: &str,
    finished: bool,
) {
    let _ = window.emit(
        "image-library-progress",
        ImageLibraryProgress {
            phase: phase.to_string(),
            current,
            total,
            reference: reference.to_string(),
            percent,
            message: message.to_string(),
            finished,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "deploy-desktop-image-library-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_offline_dir_migrates_legacy_chinese_directory_on_upgrade() {
        let base = temp_dir("offline-dir");
        let preferred = base.join(DEFAULT_DIR_NAME).join(DEFAULT_PACKAGE_DIR);
        let legacy_root = base.join(LEGACY_DIR_NAMES[1]);
        let legacy_pkg = legacy_root.join(LEGACY_PACKAGE_DIR);
        let legacy_docker = legacy_root.join(LEGACY_DOCKER_BUNDLE_DIR);

        assert_eq!(resolve_default_offline_dir(&base), preferred);

        fs::create_dir_all(&legacy_pkg).unwrap();
        fs::create_dir_all(&legacy_docker).unwrap();
        fs::write(legacy_pkg.join("demo.tar"), b"img").unwrap();
        fs::write(legacy_docker.join("docker-bundle-x86_64-29.10.2.tgz"), b"tgz").unwrap();

        assert_eq!(resolve_default_offline_dir(&base), preferred);
        assert!(preferred.join("demo.tar").is_file());
        assert!(base
            .join(DEFAULT_DIR_NAME)
            .join(DEFAULT_DOCKER_BUNDLE_DIR)
            .join("docker-bundle-x86_64-29.10.2.tgz")
            .is_file());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_names_are_safe_and_end_with_tar() {
        assert_eq!(
            archive_name_for("registry.example.com/demo/app:1.0.0", None),
            "registry.example.com_demo_app_1.0.0.tar"
        );
        assert_eq!(
            archive_name_for("nginx:1.27-alpine", Some("linux/amd64")),
            "nginx_1.27-alpine_linux-amd64.tar"
        );
        assert_eq!(
            archive_name_for("redis:7.2.8", Some("linux/arm64")),
            "redis_7.2.8_linux-arm64.tar"
        );
        assert_eq!(
            archive_name_for("../../etc/passwd", None),
            "_.._etc_passwd.tar"
        );
        assert!(!archive_name_for("a/b:c", Some("linux/amd64")).contains('/'));
    }

    #[test]
    fn pulls_require_a_fixed_digest() {
        let digest = "a".repeat(64);
        assert!(validate_pull_reference(&format!("registry.example.com/demo/app@sha256:{digest}")).is_ok());
        assert!(validate_pull_reference("demo/app:latest").is_err());
        assert!(validate_pull_reference("demo/app@sha256:abc").is_err());
        assert!(validate_pull_reference(&format!("https://registry.example.com/app@sha256:{digest}")).is_err());
    }

    #[test]
    fn docker_sizes_are_parsed() {
        assert_eq!(parse_docker_size("145MB"), 145_000_000);
        assert_eq!(parse_docker_size("1.2GB"), 1_200_000_000);
        assert_eq!(parse_docker_size("512MiB"), 512 * 1024 * 1024);
        assert_eq!(parse_docker_size("0B"), 0);
    }

    #[test]
    fn docker_image_rows_are_parsed() {
        let tagged = parse_docker_image_line(
            r#"{"Containers":"0","CreatedAt":"2026-10-19 23:23:30 +0800 CST","Digest":"\u003cnone\u003e","ID":"sha256:ca1a","Repository":"demo/app","SharedSize":"N/A","Size":"55.6MB","Tag":"latest","UniqueSize":"N/A"}"#,
        )
        .unwrap();
        assert_eq!(tagged.reference, "demo/app:latest");
        assert_eq!(tagged.size_bytes, 55_600_000);
        assert!(tagged.exportable);

        let untagged = parse_docker_image_line(
            r#"{"CreatedAt":"2026-10-19 23:23:30 +0800 CST","Digest":"<none>","ID":"sha256:deadbeef","Repository":"<none>","Size":"12MB","Tag":"<none>"}"#,
        )
        .unwrap();
        assert_eq!(untagged.reference, "sha256:deadbeef");
        assert!(!untagged.exportable);
        assert_eq!(untagged.size_text, "12MB");
    }

    #[test]
    fn docker_image_architectures_are_parsed() {
        let parsed = parse_docker_image_architectures(
            "sha256:ca1a\tlinux/amd64\nsha256:deadbeef\tlinux/arm64\nbroken\n",
        );
        assert_eq!(parsed.get("sha256:ca1a").map(String::as_str), Some("linux/amd64"));
        assert_eq!(
            parsed.get("sha256:deadbeef").map(String::as_str),
            Some("linux/arm64")
        );
        assert_eq!(parsed.len(), 2);
    }

    #[test]
    fn package_names_reject_traversal_and_non_images() {
        assert!(safe_package_name("../app.tar").is_err());
        assert!(safe_package_name("images.json").is_err());
        assert_eq!(safe_package_name("app.tar").unwrap(), "app.tar");
    }

    #[test]
    fn manifest_scan_maps_packages_to_images() {
        let dir = temp_dir("scan");
        fs::write(dir.join("app.tar"), b"image").unwrap();
        fs::write(
            dir.join(MANIFEST_FILE),
            r#"{"schemaVersion":1,"files":[{"file":"app.tar","images":["demo/app:1"]}]}"#,
        )
        .unwrap();

        let scan = scan_offline_dir(&dir).unwrap();
        assert!(scan.exists);
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].image_refs, vec!["demo/app:1"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exporting_one_image_keeps_other_manifest_entries() {
        let dir = temp_dir("manifest");
        fs::write(
            dir.join(MANIFEST_FILE),
            r#"{"schemaVersion":1,"files":[
                {"file":"stack.tar.gz","images":["demo/backend:1","demo/gateway:1"]},
                {"file":"app.tar","images":["demo/app:1"]}
            ]}"#,
        )
        .unwrap();

        update_manifest_for_exports(
            &dir,
            &[(
                "demo/backend:1".to_string(),
                "backend.tar".to_string(),
                None,
            )],
        )
        .unwrap();

        let manifest = read_manifest(&dir);
        let map = manifest_file_map(&manifest);
        assert_eq!(map.get("stack.tar.gz").unwrap(), &vec!["demo/gateway:1"]);
        assert_eq!(map.get("app.tar").unwrap(), &vec!["demo/app:1"]);
        assert_eq!(map.get("backend.tar").unwrap(), &vec!["demo/backend:1"]);

        // 同一镜像的不同平台离线包并存
        update_manifest_for_exports(
            &dir,
            &[(
                "nginx:1.27-alpine".to_string(),
                "nginx_1.27-alpine_linux-amd64.tar".to_string(),
                Some("linux/amd64".to_string()),
            )],
        )
        .unwrap();
        update_manifest_for_exports(
            &dir,
            &[(
                "nginx:1.27-alpine".to_string(),
                "nginx_1.27-alpine_linux-arm64.tar".to_string(),
                Some("linux/arm64".to_string()),
            )],
        )
        .unwrap();
        let manifest = read_manifest(&dir);
        let map = manifest_file_map(&manifest);
        assert_eq!(
            map.get("nginx_1.27-alpine_linux-amd64.tar").unwrap(),
            &vec!["nginx:1.27-alpine"]
        );
        assert_eq!(
            map.get("nginx_1.27-alpine_linux-arm64.tar").unwrap(),
            &vec!["nginx:1.27-alpine"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_names_keep_existing_untracked_files() {
        let dir = temp_dir("unique");
        fs::write(dir.join("app.tar"), b"x").unwrap();
        let existing = existing_package_names(&dir);
        let manifest = HashMap::new();
        assert_eq!(
            unique_archive_name("app", None, &manifest, &existing),
            "app-2.tar"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_docker_config_keeps_context_and_drops_saved_credentials() {
        let dir = temp_dir("docker-context");
        let source = dir.join("source");
        fs::create_dir_all(source.join("contexts/meta/demo")).unwrap();
        fs::create_dir_all(source.join("certs.d/registry.example.com")).unwrap();
        fs::write(
            source.join("config.json"),
            r#"{
                "currentContext": "orbstack",
                "credsStore": "desktop",
                "auths": {"registry.example.com": {"auth": "secret"}}
            }"#,
        )
        .unwrap();
        fs::write(source.join("contexts/meta/demo/meta.json"), b"{}").unwrap();
        fs::write(
            source.join("certs.d/registry.example.com/ca.crt"),
            b"certificate",
        )
        .unwrap();

        let config = TempDockerConfig::create_from(Some(&source)).unwrap();
        let copied: serde_json::Value =
            serde_json::from_slice(&fs::read(config.path.join("config.json")).unwrap()).unwrap();
        assert_eq!(copied["currentContext"], "orbstack");
        assert!(copied.get("credsStore").is_none());
        assert!(copied.get("auths").is_none());
        assert!(config.path.join("contexts/meta/demo/meta.json").is_file());
        assert!(config
            .path
            .join("certs.d/registry.example.com/ca.crt")
            .is_file());

        let path = config.path.clone();
        drop(config);
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
