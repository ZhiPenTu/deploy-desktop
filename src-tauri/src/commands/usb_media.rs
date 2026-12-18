//! USB 中转：把本机交付包与离线镜像包写入 USB 介质，或从介质读回用于部署更新。
//!
//! 写入的介质目录位于所选目录下的 `deploy-cabin-media/`，结构如下：
//!
//! ```text
//! deploy-cabin-media/
//!   media.json                 介质清单（条目、大小与摘要）
//!   artifacts/<名称>-<版本>.tgz 交付包
//!   images/<离线包文件名>        镜像离线包
//!   docker-bundles/<文件名>      Docker 环境离线包
//! ```
//!
//! 写入时先落同目录临时文件再改名，摘要与大小在复制过程中计算并写入清单；
//! 读取时兼容介质清单，也识别直接放在所选目录中的交付包。
//! 介质内容只用于跨机转运，不保存凭据或制品源配置。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use tauri::ipc::Channel;
use tauri::AppHandle;

use super::artifact::MAX_ARTIFACT_BYTES;
use super::bundle::BundleMetadata;
use crate::core::atomic_file;

const MEDIA_ROOT_NAME: &str = "deploy-cabin-media";
const LEGACY_MEDIA_ROOT_NAME: &str = "部署舱介质";
const MANIFEST_FILE: &str = "media.json";
const ARTIFACT_DIR: &str = "artifacts";
const IMAGE_DIR: &str = "images";
const DOCKER_BUNDLE_DIR: &str = "docker-bundles";
const DIRECT_ARTIFACT_PREFIX: &str = "file:";
const SCHEMA_VERSION: u32 = 1;
const COPY_BUFFER: usize = 1024 * 1024;
const PROGRESS_INTERVAL_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MediaManifest {
    schema_version: u32,
    updated_at: String,
    entries: Vec<MediaEntry>,
}

impl Default for MediaManifest {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            updated_at: String::new(),
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaEntry {
    pub id: String,
    pub kind: String,
    pub file: String,
    pub label: String,
    pub version: String,
    pub product: String,
    pub display_name: String,
    pub images: Vec<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub added_at: String,
}

impl Default for MediaEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: String::new(),
            file: String::new(),
            label: String::new(),
            version: String::new(),
            product: String::new(),
            display_name: String::new(),
            images: Vec::new(),
            size_bytes: 0,
            sha256: String::new(),
            added_at: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbEntryView {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub version: String,
    pub product: String,
    pub display_name: String,
    pub images: Vec<String>,
    pub file: String,
    pub file_path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub added_at: String,
    pub present: bool,
    pub issue: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbMediaScan {
    pub selected_dir: String,
    pub root_dir: String,
    pub exists: bool,
    pub writable: bool,
    pub entries: Vec<UsbEntryView>,
    pub total_bytes: u64,
    pub manifest_error: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBundleSummary {
    pub archive: String,
    pub label: String,
    pub product: String,
    pub version: String,
    pub commit: String,
    pub source_name: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDockerBundleSummary {
    pub path: String,
    pub file_name: String,
    pub arch: String,
    pub label: String,
    pub version: String,
    pub compose_version: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbItemResult {
    pub kind: String,
    pub label: String,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbExportResult {
    pub written: usize,
    pub failed: usize,
    pub items: Vec<UsbItemResult>,
    pub scan: UsbMediaScan,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbVerification {
    pub valid: bool,
    pub message: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbImageImport {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbProgress {
    pub phase: String,
    pub current: usize,
    pub total: usize,
    pub label: String,
    pub percent: usize,
    pub message: String,
    pub finished: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbImageInput {
    pub path: String,
    #[serde(default)]
    pub images: Vec<String>,
}

struct MediaRoots {
    selected: PathBuf,
    root: PathBuf,
    legacy_root: Option<PathBuf>,
    artifacts: PathBuf,
    images: PathBuf,
    docker_bundles: PathBuf,
}

#[tauri::command]
pub async fn scan_usb_media(media_dir: String) -> Result<UsbMediaScan, String> {
    crate::commands::blocking::run(move || scan_usb_media_blocking(&media_dir)).await
}

#[tauri::command]
pub async fn list_local_artifact_bundles(
    app: AppHandle,
) -> Result<Vec<LocalBundleSummary>, String> {
    crate::commands::blocking::run(move || {
        let config_root = crate::core::config::app_config_dir(&app)?;
        let source_names = super::artifact::artifact_source_names(&app);
        list_local_bundles_blocking(&config_root, &source_names)
    })
    .await
}

#[tauri::command]
pub async fn list_local_docker_bundles(
    app: AppHandle,
) -> Result<Vec<LocalDockerBundleSummary>, String> {
    crate::commands::blocking::run(move || {
        let dir = super::docker_bundle::bundle_cache_dir_for_app(&app)?;
        Ok(list_local_docker_bundles_blocking(&dir))
    })
    .await
}

#[tauri::command]
pub async fn verify_usb_entry(media_dir: String, entry_id: String) -> Result<UsbVerification, String> {
    crate::commands::blocking::run(move || verify_usb_entry_blocking(&media_dir, &entry_id)).await
}

#[tauri::command]
pub async fn export_usb_media(
    app: AppHandle,
    media_dir: String,
    artifact_files: Vec<String>,
    image_files: Vec<UsbImageInput>,
    docker_bundle_files: Option<Vec<String>>,
    on_event: Channel<UsbProgress>,
) -> Result<UsbExportResult, String> {
    let config_root = crate::core::config::app_config_dir(&app)?;
    crate::commands::blocking::run(move || {
        export_usb_media_blocking(
            &config_root,
            &media_dir,
            artifact_files,
            image_files,
            docker_bundle_files.unwrap_or_default(),
            &on_event,
        )
    })
    .await
}

#[tauri::command]
pub async fn import_usb_image(
    app: AppHandle,
    media_dir: String,
    entry_id: String,
    on_event: Channel<UsbProgress>,
) -> Result<UsbImageImport, String> {
    crate::commands::blocking::run(move || {
        import_usb_image_blocking(&app, &media_dir, &entry_id, &on_event)
    })
    .await
}

fn scan_usb_media_blocking(media_dir: &str) -> Result<UsbMediaScan, String> {
    let roots = resolve_media(media_dir)?;
    let exists = roots.root.is_dir() || roots.legacy_root.is_some();
    let writable = roots.writable_parent();
    let mut views = Vec::new();
    let mut listed = HashSet::new();
    let mut manifest_error = String::new();

    for (root, prefix) in roots.manifest_locations() {
        match load_manifest(root) {
            Ok(Some(manifest)) => {
                for entry in manifest.entries {
                    if let Some(relative) = safe_relative(&entry.file) {
                        listed.insert(root.join(relative));
                    }
                    let mut view = entry_view(root, &entry);
                    view.id = format!("{prefix}{}", entry.id);
                    views.push(view);
                }
            }
            Ok(None) => {}
            Err(error) => manifest_error = error,
        }
    }

    let files = fs::read_dir(&roots.selected)
        .map_err(|error| format!("无法读取所选目录：{error}"))?;
    for file in files.flatten() {
        let path = file.path();
        if !listed.contains(&path) {
            if let Some(view) = direct_artifact_view(&path) {
                views.push(view);
            }
        }
    }

    let total_bytes = views
        .iter()
        .fold(0u64, |sum, view| sum.saturating_add(view.size_bytes));
    views.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| right.added_at.cmp(&left.added_at))
            .then_with(|| left.label.cmp(&right.label))
    });

    Ok(UsbMediaScan {
        selected_dir: roots.selected.display().to_string(),
        root_dir: roots.root.display().to_string(),
        exists,
        writable,
        entries: views,
        total_bytes,
        manifest_error,
    })
}

fn direct_artifact_view(path: &Path) -> Option<UsbEntryView> {
    let name = path.file_name()?.to_str()?;
    if !is_direct_artifact_name(name) {
        return None;
    }
    let file = fs::symlink_metadata(path).ok()?;
    if !file.is_file() || file.len() > MAX_ARTIFACT_BYTES {
        return None;
    }
    let metadata = super::bundle::archive_metadata(path)?;
    let version = metadata.version.trim();
    if version.is_empty() {
        return None;
    }
    Some(UsbEntryView {
        id: format!("{DIRECT_ARTIFACT_PREFIX}{name}"),
        kind: String::from("artifact"),
        label: display_label(&metadata),
        version: version.to_string(),
        product: metadata.product,
        display_name: metadata.display_name,
        images: Vec::new(),
        file: name.to_string(),
        file_path: path.to_string_lossy().into_owned(),
        size_bytes: file.len(),
        sha256: String::new(),
        added_at: String::new(),
        present: true,
        issue: String::new(),
    })
}

fn export_usb_media_blocking(
    config_root: &Path,
    media_dir: &str,
    artifact_files: Vec<String>,
    image_files: Vec<UsbImageInput>,
    docker_bundle_files: Vec<String>,
    on_event: &Channel<UsbProgress>,
) -> Result<UsbExportResult, String> {
    if artifact_files.is_empty() && image_files.is_empty() && docker_bundle_files.is_empty() {
        return Err("请选择要写入 USB 的交付包、镜像包或 Docker 环境包".to_string());
    }

    let roots = resolve_media_for_write(media_dir, config_root)?;
    fs::create_dir_all(&roots.artifacts)
        .map_err(|error| format!("创建介质目录失败：{error}"))?;
    fs::create_dir_all(&roots.images).map_err(|error| format!("创建介质目录失败：{error}"))?;
    fs::create_dir_all(&roots.docker_bundles)
        .map_err(|error| format!("创建介质目录失败：{error}"))?;

    let mut manifest = load_manifest(&roots.root)?.unwrap_or_default();
    let artifact_files = dedupe(artifact_files);
    let docker_bundle_files = dedupe(docker_bundle_files);
    let artifact_total = artifact_files.len();
    let image_total = image_files.len();
    let total = artifact_total + image_total + docker_bundle_files.len();
    let mut items = Vec::with_capacity(total);
    let mut written = 0usize;
    let mut failed = 0usize;
    let mut used_names: Vec<String> = Vec::new();
    let stamp = timestamp_text();

    for (index, raw_file) in artifact_files.iter().enumerate() {
        let current = index + 1;
        let source = PathBuf::from(raw_file);
        emit(
            on_event,
            "artifact",
            current,
            total,
            raw_file,
            progress_percent(index, total),
            "正在写入交付包",
            false,
        );
        match write_artifact_archive(
            &roots,
            &source,
            &mut used_names,
            &stamp,
            |percent| {
                emit(
                    on_event,
                    "artifact",
                    current,
                    total,
                    raw_file,
                    progress_percent(index, total) + percent / total.max(1),
                    "正在写入交付包",
                    false,
                );
            },
        ) {
            Ok(mut entry) => {
                let label = entry.label.clone();
                manifest
                    .entries
                    .retain(|item| item.id != entry.id && item.file != entry.file);
                entry.added_at = stamp.clone();
                manifest.entries.push(entry);
                written += 1;
                items.push(UsbItemResult {
                    kind: String::from("artifact"),
                    label,
                    success: true,
                    message: String::from("已写入"),
                });
            }
            Err(error) => {
                failed += 1;
                items.push(UsbItemResult {
                    kind: String::from("artifact"),
                    label: label_for_path(&source),
                    success: false,
                    message: error,
                });
            }
        }
    }

    for (index, input) in image_files.into_iter().enumerate() {
        let current = artifact_total + index + 1;
        let source = PathBuf::from(input.path.trim());
        let label = label_for_path(&source);
        emit(
            on_event,
            "image",
            current,
            total,
            &label,
            progress_percent(artifact_total + index, total),
            "正在写入镜像包",
            false,
        );
        match write_image(
            &roots,
            &source,
            &input.images,
            &mut used_names,
            &stamp,
            |percent| {
                let base = progress_percent(artifact_total + index, total);
                let span = if total == 0 { 100 } else { 100 / total };
                emit(
                    on_event,
                    "image",
                    current,
                    total,
                    &label,
                    base + percent.saturating_mul(span) / 100,
                    "正在写入镜像包",
                    false,
                );
            },
        ) {
            Ok(mut entry) => {
                let entry_label = entry.label.clone();
                manifest
                    .entries
                    .retain(|item| item.id != entry.id && item.file != entry.file);
                entry.added_at = stamp.clone();
                manifest.entries.push(entry);
                written += 1;
                items.push(UsbItemResult {
                    kind: String::from("image"),
                    label: entry_label,
                    success: true,
                    message: String::from("已写入"),
                });
            }
            Err(error) => {
                failed += 1;
                items.push(UsbItemResult {
                    kind: String::from("image"),
                    label,
                    success: false,
                    message: error,
                });
            }
        }
    }

    for (index, raw_file) in docker_bundle_files.into_iter().enumerate() {
        let current = artifact_total + image_total + index + 1;
        let source = PathBuf::from(raw_file.trim());
        let label = label_for_path(&source);
        emit(
            on_event,
            "docker",
            current,
            total,
            &label,
            progress_percent(artifact_total + image_total + index, total),
            "正在写入 Docker 环境包",
            false,
        );
        match write_docker_bundle(&roots, &source, &mut used_names, &stamp, |percent| {
            let base = progress_percent(artifact_total + image_total + index, total);
            let span = if total == 0 { 100 } else { 100 / total };
            emit(
                on_event,
                "docker",
                current,
                total,
                &label,
                base + percent.saturating_mul(span) / 100,
                "正在写入 Docker 环境包",
                false,
            );
        }) {
            Ok(mut entry) => {
                let entry_label = entry.label.clone();
                manifest
                    .entries
                    .retain(|item| item.id != entry.id && item.file != entry.file);
                entry.added_at = stamp.clone();
                manifest.entries.push(entry);
                written += 1;
                items.push(UsbItemResult {
                    kind: String::from("docker"),
                    label: entry_label,
                    success: true,
                    message: String::from("已写入"),
                });
            }
            Err(error) => {
                failed += 1;
                items.push(UsbItemResult {
                    kind: String::from("docker"),
                    label,
                    success: false,
                    message: error,
                });
            }
        }
    }

    if written > 0 {
        manifest.schema_version = SCHEMA_VERSION;
        manifest.updated_at = stamp;
        save_manifest(&roots.root, &manifest)?;
    }

    emit(
        on_event,
        "done",
        total,
        total,
        "",
        100,
        "写入完成",
        true,
    );

    let scan = scan_usb_media_blocking(media_dir)?;
    Ok(UsbExportResult {
        written,
        failed,
        items,
        scan,
    })
}

fn import_usb_image_blocking(
    app: &AppHandle,
    media_dir: &str,
    entry_id: &str,
    on_event: &Channel<UsbProgress>,
) -> Result<UsbImageImport, String> {
    let roots = resolve_media(media_dir)?;
    let (root, entry) = listed_media_entry(&roots, entry_id)?;
    let is_docker_bundle = entry.kind == "docker";
    if entry.kind != "image" && !is_docker_bundle {
        return Err("该条目不是镜像包或 Docker 环境包".to_string());
    }

    let source = resolve_entry_file(root, &entry)?;
    let file_name = entry_file_name(&entry)?;
    let valid_ext = if is_docker_bundle {
        let lower = file_name.to_ascii_lowercase();
        lower.ends_with(".tgz") || lower.ends_with(".tar.gz")
    } else {
        is_image_file(&file_name)
    };
    if !valid_ext {
        return Err("介质中的离线包文件名无效，请重新写入".to_string());
    }

    let kind_label = if is_docker_bundle { "Docker 环境包" } else { "镜像包" };
    emit(
        on_event,
        "verify",
        1,
        1,
        &entry.label,
        0,
        &format!("正在校验{kind_label}"),
        false,
    );
    let size = entry.size_bytes;
    let digest = hash_file_with_progress(&source, size, |percent| {
        emit(
            on_event,
            "verify",
            1,
            1,
            &entry.label,
            percent / 2,
            &format!("正在校验{kind_label}"),
            false,
        );
    })?;
    if digest != entry.sha256 {
        return Err(format!("{kind_label}校验未通过，文件可能已损坏，请重新写入 USB"));
    }

    let dest_dir = if is_docker_bundle {
        super::docker_bundle::bundle_cache_dir_for_app(app)?
    } else {
        super::image_library::effective_offline_dir(app)
    };
    fs::create_dir_all(&dest_dir).map_err(|error| format!("创建目标离线目录失败：{error}"))?;
    let target = dest_dir.join(&file_name);
    let mut message = if is_docker_bundle {
        String::from("已复制到 Docker 环境离线包目录")
    } else {
        String::from("已复制到离线镜像包目录")
    };
    if target.is_file() {
        let existing = super::bundle::sha256_path(&target)?;
        if existing == entry.sha256 {
            message = if is_docker_bundle {
                String::from("本机已有相同的 Docker 环境离线包")
            } else {
                String::from("离线包目录中已有相同的镜像包")
            };
            if !is_docker_bundle {
                super::image_library::record_offline_package(&dest_dir, &file_name, &entry.images)?;
            }
            emit(
                on_event,
                "done",
                1,
                1,
                &entry.label,
                100,
                &message,
                true,
            );
            return Ok(UsbImageImport {
                path: target.display().to_string(),
                message,
            });
        }
        return Err(format!(
            "目标目录中已有同名但内容不同的文件：{file_name}，请先处理后再导入"
        ));
    }

    emit(
        on_event,
        "copy",
        1,
        1,
        &entry.label,
        50,
        &format!("正在复制{kind_label}"),
        false,
    );
    let (written_digest, written_size) = copy_file_hashed(&source, &target, |percent| {
        emit(
            on_event,
            "copy",
            1,
            1,
            &entry.label,
            50 + percent / 2,
            &format!("正在复制{kind_label}"),
            false,
        );
    })?;
    if written_digest != entry.sha256 || written_size != entry.size_bytes {
        let _ = fs::remove_file(&target);
        return Err(format!("{kind_label}复制后校验未通过，请重试"));
    }
    if !is_docker_bundle {
        super::image_library::record_offline_package(&dest_dir, &file_name, &entry.images)?;
    }

    emit(
        on_event,
        "done",
        1,
        1,
        &entry.label,
        100,
        &message,
        true,
    );
    Ok(UsbImageImport {
        path: target.display().to_string(),
        message,
    })
}

fn verify_usb_entry_blocking(media_dir: &str, entry_id: &str) -> Result<UsbVerification, String> {
    let roots = resolve_media(media_dir)?;
    if let Some(name) = entry_id.strip_prefix(DIRECT_ARTIFACT_PREFIX) {
        if !is_direct_artifact_name(name) {
            return Err("所选交付包路径无效，请刷新介质后重新选择".to_string());
        }
        let listed = load_manifest(&roots.selected)
            .ok()
            .flatten()
            .is_some_and(|manifest| manifest.entries.iter().any(|entry| entry.file.trim() == name));
        if listed {
            return Err("所选交付包已加入介质清单，请刷新介质后重新选择".to_string());
        }
        let path = roots.selected.join(name);
        media_file_size(&roots.selected, Path::new(name))?;
        return Ok(UsbVerification {
            valid: true,
            message: String::new(),
            file_path: path.to_string_lossy().into_owned(),
        });
    }
    let (root, entry) = listed_media_entry(&roots, entry_id)?;
    let source = resolve_entry_file(root, &entry)?;
    let size = fs::metadata(&source)
        .map_err(|error| format!("读取介质文件失败：{error}"))?
        .len();
    if size != entry.size_bytes {
        return Ok(UsbVerification {
            valid: false,
            message: String::from("文件大小与介质清单不一致，可能未写入完整"),
            file_path: String::new(),
        });
    }
    let digest = super::bundle::sha256_path(&source)?;
    if digest != entry.sha256 {
        return Ok(UsbVerification {
            valid: false,
            message: String::from("文件内容校验未通过，请重新写入 USB"),
            file_path: String::new(),
        });
    }
    Ok(UsbVerification {
        valid: true,
        message: String::from("校验通过"),
        file_path: source.to_string_lossy().into_owned(),
    })
}

fn listed_media_entry<'a>(
    roots: &'a MediaRoots,
    entry_id: &str,
) -> Result<(&'a Path, MediaEntry), String> {
    let (root, id) = roots
        .manifest_locations()
        .find_map(|(root, prefix)| entry_id.strip_prefix(prefix).map(|id| (root, id)))
        .ok_or_else(|| "所选条目无效，请刷新介质后重试".to_string())?;
    let entry = load_manifest(root)?
        .and_then(|manifest| manifest.entries.into_iter().find(|item| item.id == id))
        .ok_or_else(|| "该内容已不在介质清单中，请刷新后重试".to_string())?;
    Ok((root, entry))
}

fn list_local_bundles_blocking(
    config_root: &Path,
    source_names: &[(String, String)],
) -> Result<Vec<LocalBundleSummary>, String> {
    let bundles_root = super::artifact::bundles_dir(config_root);
    if !bundles_root.is_dir() {
        return Ok(Vec::new());
    }

    let mut candidates: Vec<(String, LocalBundleSummary)> = Vec::new();
    let Ok(sources) = fs::read_dir(&bundles_root) else {
        return Ok(Vec::new());
    };
    for source_entry in sources.flatten() {
        let source_id = source_entry.file_name().to_string_lossy().to_string();
        if source_id.is_empty() || source_id.starts_with('.') || source_id == "local" {
            continue;
        }
        let Ok(source_type) = source_entry.file_type() else {
            continue;
        };
        if !source_type.is_dir() || source_type.is_symlink() {
            continue;
        }

        let Ok(files) = fs::read_dir(source_entry.path()) else {
            continue;
        };
        for file in files.flatten() {
            let file_name = file.file_name().to_string_lossy().to_string();
            if file_name.starts_with('.') || !is_artifact_archive_name(&file_name) {
                continue;
            }
            let path = file.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.file_type().is_symlink() {
                continue;
            }
            let Some(bundle_meta) = super::bundle::cached_archive_metadata(&path) else {
                continue;
            };
            let version = bundle_meta.version.trim().to_string();
            if version.is_empty() {
                continue;
            }
            let source_name = source_names
                .iter()
                .find(|(id, _)| id == &source_id)
                .map(|(_, name)| name.clone())
                .unwrap_or_default();
            let label = display_label(&bundle_meta);
            let commit = if bundle_meta.commit_short.trim().is_empty() {
                bundle_meta.commit.trim().to_string()
            } else {
                bundle_meta.commit_short.trim().to_string()
            };
            candidates.push((
                source_id.clone(),
                LocalBundleSummary {
                    archive: path.display().to_string(),
                    label,
                    product: bundle_meta.product.trim().to_string(),
                    version,
                    commit,
                    source_name,
                    size_bytes: meta.len(),
                    modified_ms: modified_ms(&path),
                },
            ));
        }
    }

    candidates.sort_by(|left, right| right.1.modified_ms.cmp(&left.1.modified_ms));
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();
    for (source_id, item) in candidates {
        if seen.insert((source_id, item.version.clone())) {
            items.push(item);
        }
    }
    Ok(items)
}

fn write_artifact_archive(
    roots: &MediaRoots,
    source: &Path,
    used_names: &mut Vec<String>,
    stamp: &str,
    mut progress: impl FnMut(usize),
) -> Result<MediaEntry, String> {
    let raw = source.display().to_string();
    if raw.trim().is_empty() {
        return Err(String::from("交付包路径为空"));
    }
    let meta = fs::symlink_metadata(source)
        .map_err(|error| format!("无法读取所选交付包：{error}"))?;
    if meta.file_type().is_symlink() {
        return Err(String::from(
            "不能使用符号链接作为交付包，请选择制品源下载的原始压缩包",
        ));
    }
    if !meta.is_file() {
        return Err(String::from("所选交付包不是原始压缩包，请重新选择"));
    }
    ensure_outside_media(source, &roots.root)?;

    let source_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| String::from("交付包文件名无法识别，请重新下载"))?;
    if !is_artifact_archive_name(source_name) {
        return Err(String::from("只能写入 .tgz 或 .tar.gz 原始交付包"));
    }
    let bundle_meta = super::bundle::cached_archive_metadata(source).ok_or_else(|| {
        String::from("交付包缺少可用的 bundle.json，请从制品中心重新下载后重试")
    })?;
    let version = bundle_meta.version.trim();
    if version.is_empty() {
        return Err(String::from("交付包未声明版本号，无法写入 USB"));
    }
    let label = display_label(&bundle_meta);
    let (_, extension) = split_extension(source_name);
    let extension = if extension.eq_ignore_ascii_case(".tar.gz") {
        ".tar.gz"
    } else {
        ".tgz"
    };
    let name_base = if !bundle_meta.product.trim().is_empty() {
        bundle_meta.product.trim()
    } else {
        label.as_str()
    };
    let file_name = unique_name(
        used_names,
        &format!(
            "{}-{}{}",
            sanitize_name(name_base, "artifact"),
            sanitize_name(version, "version"),
            extension
        ),
    );
    let target = roots.artifacts.join(&file_name);
    let relative = format!("{ARTIFACT_DIR}/{file_name}");
    let (digest, size) = copy_file_hashed(source, &target, &mut progress)?;
    progress(100);

    Ok(MediaEntry {
        id: entry_id("artifact", &digest),
        kind: String::from("artifact"),
        file: relative,
        label,
        version: version.to_string(),
        product: bundle_meta.product.trim().to_string(),
        display_name: bundle_meta.display_name.trim().to_string(),
        images: Vec::new(),
        size_bytes: size,
        sha256: digest,
        added_at: stamp.to_string(),
    })
}

fn write_image(
    roots: &MediaRoots,
    source: &Path,
    images: &[String],
    used_names: &mut Vec<String>,
    stamp: &str,
    mut progress: impl FnMut(usize),
) -> Result<MediaEntry, String> {
    let meta = fs::symlink_metadata(source)
        .map_err(|error| format!("无法读取所选镜像包：{error}"))?;
    if meta.file_type().is_symlink() {
        return Err(String::from("不能使用符号链接作为镜像包，请选择实际文件"));
    }
    if !meta.is_file() {
        return Err(String::from("所选镜像包不是文件，请重新选择"));
    }
    ensure_outside_media(source, &roots.root)?;
    let file_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| String::from("镜像包文件名无法识别，请重新导出"))?
        .to_string();
    if !is_image_file(&file_name) {
        return Err(String::from("只能写入 .tar、.tgz 或 .tar.gz 镜像包"));
    }
    let file_name = unique_name(used_names, &file_name);
    let target = roots.images.join(&file_name);
    let relative = format!("{IMAGE_DIR}/{file_name}");
    let (digest, size) = match copy_file_hashed(source, &target, &mut progress) {
        Ok(value) => value,
        Err(error) => return Err(error),
    };

    Ok(MediaEntry {
        id: entry_id("image", &digest),
        kind: String::from("image"),
        file: relative,
        label: file_name,
        version: String::new(),
        product: String::new(),
        display_name: String::new(),
        images: images.to_vec(),
        size_bytes: size,
        sha256: digest,
        added_at: stamp.to_string(),
    })
}

fn list_local_docker_bundles_blocking(dir: &Path) -> Vec<LocalDockerBundleSummary> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || !super::docker_bundle::bundle_archive_is_complete(&path) {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        let Some((arch, version, compose_version)) =
            super::docker_bundle::parse_bundle_file_name(&file_name)
        else {
            continue;
        };
        let label = match arch.as_str() {
            "x86_64" => "AMD64（x86_64）".to_string(),
            "aarch64" => "ARM64（aarch64）".to_string(),
            other => other.to_string(),
        };
        let meta = fs::metadata(&path).ok();
        let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified_ms = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        items.push(LocalDockerBundleSummary {
            path: path.display().to_string(),
            file_name,
            arch,
            label,
            version,
            compose_version: compose_version.unwrap_or_default(),
            size_bytes,
            modified_ms,
        });
    }
    items.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then_with(|| a.file_name.cmp(&b.file_name)));
    items
}

fn write_docker_bundle(
    roots: &MediaRoots,
    source: &Path,
    used_names: &mut Vec<String>,
    stamp: &str,
    mut progress: impl FnMut(usize),
) -> Result<MediaEntry, String> {
    let meta = fs::symlink_metadata(source)
        .map_err(|error| format!("无法读取所选 Docker 环境包：{error}"))?;
    if meta.file_type().is_symlink() {
        return Err(String::from("不能使用符号链接作为 Docker 环境包，请选择实际文件"));
    }
    if !meta.is_file() {
        return Err(String::from("所选 Docker 环境包不是文件，请重新选择"));
    }
    ensure_outside_media(source, &roots.root)?;
    let file_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| String::from("Docker 环境包文件名无法识别"))?
        .to_string();
    let lower = file_name.to_ascii_lowercase();
    if !(lower.ends_with(".tgz") || lower.ends_with(".tar.gz")) {
        return Err(String::from("只能写入 .tgz 或 .tar.gz Docker 环境离线包"));
    }
    let file_name = unique_name(used_names, &file_name);
    let target = roots.docker_bundles.join(&file_name);
    let relative = format!("{DOCKER_BUNDLE_DIR}/{file_name}");
    let (digest, size) = copy_file_hashed(source, &target, &mut progress)?;

    let (arch_label, version) = super::docker_bundle::parse_bundle_file_name(&file_name)
        .map(|(arch, ver, compose_ver)| {
            let lbl = match arch.as_str() {
                "x86_64" => "Docker AMD64（x86_64）".to_string(),
                "aarch64" => "Docker ARM64（aarch64）".to_string(),
                other => format!("Docker {other}"),
            };
            let full_ver = match compose_ver {
                Some(cv) if !cv.is_empty() => format!("{ver} / Compose {cv}"),
                _ => ver,
            };
            (lbl, full_ver)
        })
        .unwrap_or_else(|| (file_name.clone(), String::new()));

    Ok(MediaEntry {
        id: entry_id("docker", &digest),
        kind: String::from("docker"),
        file: relative,
        label: file_name,
        version,
        product: String::from("Docker"),
        display_name: arch_label,
        images: Vec::new(),
        size_bytes: size,
        sha256: digest,
        added_at: stamp.to_string(),
    })
}

fn copy_file_hashed(
    source: &Path,
    target: &Path,
    mut progress: impl FnMut(usize),
) -> Result<(String, u64), String> {
    let total = fs::metadata(source)
        .map_err(|error| format!("读取源文件失败：{error}"))?
        .len();
    let temporary = temporary_path(target);
    let _ = fs::remove_file(&temporary);
    let result = (|| {
        let mut input = fs::File::open(source)
            .map_err(|error| format!("读取源文件失败：{error}"))?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| format!("创建介质文件失败：{error}"))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; COPY_BUFFER];
        let mut written = 0u64;
        let mut reported = 0u64;
        loop {
            let read = input
                .read(&mut buffer)
                .map_err(|error| format!("读取源文件失败：{error}"))?;
            if read == 0 {
                break;
            }
            hasher
                .update(&buffer[..read]);
            output
                .write_all(&buffer[..read])
                .map_err(|error| format!("写入介质失败：{error}"))?;
            written += read as u64;
            if written - reported >= PROGRESS_INTERVAL_BYTES || written == total {
                reported = written;
                progress(percent_of(written, total));
            }
        }
        output
            .sync_all()
            .map_err(|error| format!("写入介质失败：{error}"))?;
        drop(output);
        let digest = hex_digest(hasher.finalize());
        if written != total {
            return Err(String::from("源文件在复制过程中发生变化，请重试"));
        }
        replace_file(&temporary, target)?;
        Ok((digest, written))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn hash_file_with_progress(
    path: &Path,
    total: u64,
    mut progress: impl FnMut(usize),
) -> Result<String, String> {
    let mut input = fs::File::open(path).map_err(|error| format!("读取介质文件失败：{error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut read_total = 0u64;
    let mut reported = 0u64;
    loop {
        let read = input
            .read(&mut buffer)
            .map_err(|error| format!("读取介质文件失败：{error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        read_total += read as u64;
        if read_total - reported >= PROGRESS_INTERVAL_BYTES || read_total == total {
            reported = read_total;
            progress(percent_of(read_total, total));
        }
    }
    Ok(hex_digest(hasher.finalize()))
}

fn resolve_media(media_dir: &str) -> Result<MediaRoots, String> {
    let selected = media_selection(media_dir)?;
    let root = media_root(&selected);
    let legacy_candidate = selected.join(LEGACY_MEDIA_ROOT_NAME);
    let legacy_root = (legacy_candidate != selected
        && legacy_candidate != root
        && legacy_candidate.is_dir())
    .then_some(legacy_candidate);
    Ok(MediaRoots {
        selected,
        artifacts: root.join(ARTIFACT_DIR),
        images: root.join(IMAGE_DIR),
        docker_bundles: root.join(DOCKER_BUNDLE_DIR),
        root,
        legacy_root,
    })
}

fn resolve_media_for_write(media_dir: &str, config_root: &Path) -> Result<MediaRoots, String> {
    let roots = resolve_media(media_dir)?;
    let canonical_config = fs::canonicalize(config_root)
        .map_err(|error| format!("读取应用配置目录失败：{error}"))?;
    let canonical_selected = fs::canonicalize(&roots.selected)
        .map_err(|error| format!("读取所选目录失败：{error}"))?;
    if canonical_selected.starts_with(&canonical_config) {
        return Err(String::from(
            "不能选择应用配置目录作为 USB 介质，请选择 U 盘或移动硬盘中的目录",
        ));
    }
    if !roots.writable_parent() {
        return Err(String::from("所选目录不可写入，请检查 U 盘是否已插入并解除只读"));
    }
    Ok(roots)
}

impl MediaRoots {
    fn manifest_locations(&self) -> impl Iterator<Item = (&Path, &'static str)> {
        std::iter::once((self.selected.as_path(), "selected:"))
            .chain((self.root != self.selected).then_some((self.root.as_path(), "nested:")))
            .chain(self.legacy_root.as_deref().map(|path| (path, "legacy:")))
    }

    fn writable_parent(&self) -> bool {
        match fs::symlink_metadata(&self.root) {
            Ok(metadata) => metadata.is_dir() && probe_writable(&self.root),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                probe_writable(&self.selected)
            }
            Err(_) => false,
        }
    }
}

fn media_selection(media_dir: &str) -> Result<PathBuf, String> {
    let raw = media_dir.trim();
    if raw.is_empty() {
        return Err("请先选择 USB 介质目录".to_string());
    }
    let selected = PathBuf::from(raw);
    if !selected.is_absolute() {
        return Err(String::from("请选择 USB 介质的完整路径"));
    }
    let meta = fs::symlink_metadata(&selected).map_err(|_| {
        String::from("无法访问所选目录，请确认 USB 已连接后重新选择")
    })?;
    if meta.file_type().is_symlink() {
        return Err(String::from("不能使用符号链接作为 USB 介质目录，请重新选择"));
    }
    if !meta.is_dir() {
        return Err(String::from("所选路径不是文件夹，请重新选择"));
    }
    Ok(selected)
}

fn media_root(selected: &Path) -> PathBuf {
    if matches!(
        selected.file_name().and_then(|name| name.to_str()),
        Some(MEDIA_ROOT_NAME | LEGACY_MEDIA_ROOT_NAME)
    ) {
        selected.to_path_buf()
    } else {
        selected.join(MEDIA_ROOT_NAME)
    }
}

fn probe_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(
        ".deploy-desktop-media-probe-{}",
        std::process::id()
    ));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn ensure_outside_media(source: &Path, root: &Path) -> Result<(), String> {
    let canonical_source = fs::canonicalize(source)
        .map_err(|error| format!("读取所选路径失败：{error}"))?;
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if canonical_source.starts_with(&canonical_root) {
        return Err(String::from("不能把介质内的文件再次写入介质，请选择本机文件"));
    }
    Ok(())
}

fn replace_file(temporary: &Path, target: &Path) -> Result<(), String> {
    if fs::rename(temporary, target).is_ok() {
        return Ok(());
    }
    if target.exists() {
        fs::remove_file(target).map_err(|error| format!("替换介质文件失败：{error}"))?;
        fs::rename(temporary, target).map_err(|error| format!("保存文件到介质失败：{error}"))?;
        return Ok(());
    }
    Err(String::from("保存文件到介质失败，请检查 USB 是否已满"))
}

fn entry_view(root: &Path, entry: &MediaEntry) -> UsbEntryView {
    let relative = safe_relative(&entry.file);
    let path = relative
        .as_ref()
        .map(|relative| root.join(relative))
        .unwrap_or_default();
    let mut present = false;
    let mut issue = if relative.is_none() {
        String::from("介质清单中的文件路径无效")
    } else {
        String::new()
    };
    if let Some(relative) = relative.as_ref() {
        match media_file_size(root, relative) {
            Ok(size) => {
                present = true;
                if size != entry.size_bytes {
                    issue = String::from("文件大小与清单不一致");
                }
            }
            Err(error) => issue = error,
        }
    }
    UsbEntryView {
        id: entry.id.clone(),
        kind: entry.kind.clone(),
        label: if entry.label.trim().is_empty() {
            entry.file.clone()
        } else {
            entry.label.clone()
        },
        version: entry.version.clone(),
        product: entry.product.clone(),
        display_name: entry.display_name.clone(),
        images: entry.images.clone(),
        file: entry.file.clone(),
        file_path: if present || relative.is_some() {
            path.display().to_string()
        } else {
            String::new()
        },
        size_bytes: entry.size_bytes,
        sha256: entry.sha256.clone(),
        added_at: entry.added_at.clone(),
        present: present && issue.is_empty(),
        issue,
    }
}

fn resolve_entry_file(root: &Path, entry: &MediaEntry) -> Result<PathBuf, String> {
    let relative = safe_relative(&entry.file)
        .ok_or_else(|| String::from("介质清单中的文件路径无效，请重新写入 USB").to_string())?;
    media_file_size(root, &relative)?;
    Ok(root.join(relative))
}

fn media_file_size(root: &Path, relative: &Path) -> Result<u64, String> {
    let path = root.join(relative);
    for parent in path.ancestors().skip(1).take_while(|parent| *parent != root) {
        if !fs::symlink_metadata(parent).is_ok_and(|meta| meta.is_dir()) {
            return Err(String::from("介质中的文件目录不可读取，请检查是否包含符号链接"));
        }
    }
    let meta = fs::symlink_metadata(&path)
        .map_err(|_| String::from("介质中缺少该文件，请重新写入 USB"))?;
    if !meta.is_file() {
        return Err(String::from("介质中的条目不是普通文件，请重新写入 USB"));
    }
    Ok(meta.len())
}

fn entry_file_name(entry: &MediaEntry) -> Result<String, String> {
    let relative = safe_relative(&entry.file)
        .ok_or_else(|| String::from("介质清单中的文件路径无效，请重新写入 USB").to_string())?;
    relative
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .ok_or_else(|| String::from("介质清单中的文件名无效，请重新写入 USB").to_string())
}

fn safe_relative(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.contains('\\') {
        return None;
    }
    let mut path = PathBuf::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        if part.contains(':') || part.contains('\0') {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

fn load_manifest(root: &Path) -> Result<Option<MediaManifest>, String> {
    if !fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir()) {
        return Ok(None);
    }
    let path = root.join(MANIFEST_FILE);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(String::from("无法读取介质清单，请确认 USB 已连接且未被占用")),
    }
    let content = fs::read_to_string(&path)
        .map_err(|_| String::from("无法读取介质清单，请确认 USB 已连接且未被占用"))?;
    let manifest = serde_json::from_str::<MediaManifest>(&content)
        .map_err(|_| String::from("介质清单已损坏，请重新制作介质"))?;
    Ok(Some(manifest))
}

fn save_manifest(root: &Path, manifest: &MediaManifest) -> Result<(), String> {
    let content = serde_json::to_string_pretty(manifest)
        .map_err(|error| format!("生成介质清单失败：{error}"))?;
    atomic_file::write_text_atomic(
        &root.join(MANIFEST_FILE),
        &content,
        atomic_file::FilePermission::Default,
    )
    .map_err(|error| format!("保存介质清单失败：{error}"))
}

fn display_label(meta: &BundleMetadata) -> String {
    let display = meta.display_name.trim();
    if !display.is_empty() {
        return display.to_string();
    }
    let product = meta.product.trim();
    if !product.is_empty() {
        return product.to_string();
    }
    String::from("交付包")
}

fn label_for_path(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn is_image_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tar") || lower.ends_with(".tgz") || lower.ends_with(".tar.gz")
}

fn is_artifact_archive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tgz") || lower.ends_with(".tar.gz")
}

fn is_direct_artifact_name(name: &str) -> bool {
    !name.starts_with('.')
        && name == name.trim()
        && !name.contains('/')
        && safe_relative(name).is_some()
        && is_artifact_archive_name(name)
}

fn sanitize_name(raw: &str, fallback: &str) -> String {
    let mut sanitized: String = raw
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                character
            }
        })
        .collect();
    sanitized = sanitized.trim().trim_matches('.').trim().to_string();
    if sanitized.is_empty() {
        return fallback.to_string();
    }
    if sanitized.chars().count() > 72 {
        sanitized = sanitized.chars().take(72).collect();
    }
    sanitized
}

fn unique_name(used: &mut Vec<String>, candidate: &str) -> String {
    let candidate = sanitize_name(candidate, "文件");
    let mut name = candidate.clone();
    let mut index = 2;
    while used.iter().any(|item| item == &name) {
        let (stem, extension) = split_extension(&candidate);
        name = format!("{stem}-{index}{extension}");
        index += 1;
    }
    used.push(name.clone());
    name
}

fn split_extension(name: &str) -> (String, String) {
    let lower = name.to_ascii_lowercase();
    for extension in [".tar.gz", ".tgz", ".tar"] {
        if lower.ends_with(extension) {
            let stem = name[..name.len() - extension.len()].to_string();
            return (stem, name[name.len() - extension.len()..].to_string());
        }
    }
    (name.to_string(), String::new())
}

fn temporary_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    target.with_file_name(format!(".{name}.part-{}", std::process::id()))
}

fn entry_id(kind: &str, digest: &str) -> String {
    let prefix: String = digest.chars().take(16).collect();
    format!("{kind}-{prefix}")
}

fn dedupe(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && seen.insert(value.clone()))
        .collect()
}

fn emit(
    channel: &Channel<UsbProgress>,
    phase: &str,
    current: usize,
    total: usize,
    label: &str,
    percent: usize,
    message: &str,
    finished: bool,
) {
    let _ = channel.send(UsbProgress {
        phase: phase.to_string(),
        current,
        total,
        label: label.to_string(),
        percent: percent.min(100),
        message: message.to_string(),
        finished,
    });
}

fn progress_percent(index: usize, total: usize) -> usize {
    if total == 0 {
        100
    } else {
        index.saturating_mul(100) / total
    }
}

fn percent_of(done: u64, total: u64) -> usize {
    if total == 0 {
        100
    } else {
        ((done.saturating_mul(100)) / total).min(100) as usize
    }
}

fn hex_digest(digest: impl AsRef<[u8]>) -> String {
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn timestamp_text() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_reject_escape_and_absolute_forms() {
        assert!(safe_relative("artifacts/foo.tgz").is_some());
        assert!(safe_relative("../media.json").is_none());
        assert!(safe_relative("artifacts/../../media.json").is_none());
        assert!(safe_relative("/tmp/foo.tgz").is_none());
        assert!(safe_relative("artifacts\\foo.tgz").is_none());
        assert!(safe_relative("C:/foo.tgz").is_none());
        assert!(safe_relative("").is_none());
    }

    #[test]
    fn media_root_is_created_inside_the_selected_directory() {
        let selected = Path::new("/tmp/usb");
        assert_eq!(media_root(selected), Path::new("/tmp/usb").join(MEDIA_ROOT_NAME));
        let inside = Path::new("/tmp/usb").join(MEDIA_ROOT_NAME);
        assert_eq!(media_root(&inside), inside);
    }

    #[test]
    fn file_names_keep_readable_text_and_drop_invalid_characters() {
        assert_eq!(sanitize_name("低配版 1.0.0", "交付包"), "低配版 1.0.0");
        assert_eq!(sanitize_name("a/b:c*?", "交付包"), "a_b_c__");
        assert_eq!(sanitize_name("...", "交付包"), "交付包");
        assert_eq!(sanitize_name("", "交付包"), "交付包");
    }

    #[test]
    fn duplicate_names_get_numeric_suffixes() {
        let mut used = Vec::new();
        assert_eq!(unique_name(&mut used, "app-1.0.0.tgz"), "app-1.0.0.tgz");
        assert_eq!(unique_name(&mut used, "app-1.0.0.tgz"), "app-1.0.0-2.tgz");
        assert_eq!(unique_name(&mut used, "app-1.0.0.tgz"), "app-1.0.0-3.tgz");
    }

    #[test]
    fn downloaded_artifact_is_copied_byte_for_byte() {
        let base = std::env::temp_dir().join(format!(
            "usb-media-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bundle_dir = base.join("bundle");
        fs::create_dir_all(bundle_dir.join("app")).unwrap();
        fs::write(
            bundle_dir.join("bundle.json"),
            r#"{"metadata":{"product":"demo","displayName":"演示产品","version":"1.2.3","commit":"abcdef123456"}}"#,
        )
        .unwrap();
        fs::write(bundle_dir.join("app/run.sh"), b"#!/bin/sh\necho ok\n").unwrap();
        let source_archive = base.join("source.tgz");
        write_test_archive(&bundle_dir, &source_archive);

        let root = base.join("usb").join(MEDIA_ROOT_NAME);
        fs::create_dir_all(root.join(ARTIFACT_DIR)).unwrap();
        fs::create_dir_all(root.join(IMAGE_DIR)).unwrap();
        let roots = MediaRoots {
            selected: base.join("usb"),
            artifacts: root.join(ARTIFACT_DIR),
            images: root.join(IMAGE_DIR),
            docker_bundles: root.join(DOCKER_BUNDLE_DIR),
            root: root.clone(),
            legacy_root: None,
        };

        let mut used = Vec::new();
        let entry = write_artifact_archive(
            &roots,
            &source_archive,
            &mut used,
            "2026-01-01T00:00:00Z",
            |_| {},
        )
        .expect("写入交付包");
        assert_eq!(entry.kind, "artifact");
        assert_eq!(entry.version, "1.2.3");
        assert_eq!(entry.label, "演示产品");

        // `entry.file` 使用清单内的正斜杠相对路径；与生产解析保持一致，
        // 转成当前平台的原生分隔符后再比对校验结果。
        let archive = root.join(safe_relative(&entry.file).unwrap());
        assert!(archive.is_file());
        assert_eq!(
            fs::read(&source_archive).unwrap(),
            fs::read(&archive).unwrap()
        );
        assert_eq!(entry.sha256, super::super::bundle::sha256_path(&archive).unwrap());
        assert_eq!(fs::metadata(&archive).unwrap().len(), entry.size_bytes);

        let view = entry_view(&root, &entry);
        assert!(view.present);
        assert!(view.issue.is_empty());

        let manifest = MediaManifest {
            schema_version: SCHEMA_VERSION,
            updated_at: String::from("2026-01-01T00:00:00Z"),
            entries: vec![entry.clone()],
        };
        save_manifest(&root, &manifest).expect("保存介质清单");
        let scan = scan_usb_media_blocking(&roots.selected.display().to_string())
            .expect("读取介质");
        assert!(scan.exists);
        assert!(scan.writable);
        assert_eq!(scan.entries.len(), 1);
        assert!(scan.entries[0].present);
        assert_eq!(scan.entries[0].size_bytes, entry.size_bytes);
        let verified = verify_usb_entry_blocking(
            &roots.selected.display().to_string(),
            &scan.entries[0].id,
        )
        .expect("校验介质条目");
        assert!(verified.valid);
        assert_eq!(verified.file_path, archive.display().to_string());

        fs::remove_file(&archive).unwrap();
        let missing = scan_usb_media_blocking(&roots.selected.display().to_string())
            .expect("读取介质");
        assert!(!missing.entries[0].present);
        assert!(missing.entries[0].issue.contains("缺少"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn selected_directory_lists_raw_archives_without_a_manifest() {
        let base = std::env::temp_dir().join(format!(
            "usb-media-direct-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bundle_dir = base.join("bundle");
        fs::create_dir_all(bundle_dir.join("app")).unwrap();
        fs::write(
            bundle_dir.join("bundle.json"),
            r#"{"metadata":{"product":"demo","displayName":"演示制品","version":"2.4.0","commit":"abcdef123456"}}"#,
        )
        .unwrap();
        fs::write(bundle_dir.join("app/run.sh"), b"#!/bin/sh\necho ok\n").unwrap();

        let selected = base.join("usb");
        let file = "演示制品-2.4.0.tgz";
        let archive = selected.join(file);
        write_test_archive(&bundle_dir, &archive);
        let tar_gz = selected.join("演示制品-2.4.0.tar.gz");
        fs::copy(&archive, &tar_gz).unwrap();
        let unpacked = selected.join("2.4.0");
        fs::create_dir_all(&unpacked).unwrap();
        fs::copy(bundle_dir.join("bundle.json"), unpacked.join("bundle.json")).unwrap();
        fs::write(selected.join("notes.txt"), b"notes").unwrap();
        fs::copy(&archive, selected.join(".hidden.tgz")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&archive, selected.join("link.tgz")).unwrap();

        let selected = selected.to_str().unwrap();
        let scan = scan_usb_media_blocking(selected).expect("读取所选目录");
        assert!(!scan.exists);
        assert!(scan.manifest_error.is_empty());
        assert_eq!(scan.entries.len(), 2);
        let view = scan.entries.iter().find(|view| view.file == file).unwrap();
        assert_eq!(view.id, format!("{DIRECT_ARTIFACT_PREFIX}{file}"));
        assert_eq!(view.kind, "artifact");
        assert_eq!(view.label, "演示制品");
        assert_eq!(view.version, "2.4.0");
        assert_eq!(view.file_path, archive.display().to_string());
        assert!(view.present);
        assert_eq!(scan.total_bytes, view.size_bytes * 2);

        let verified = verify_usb_entry_blocking(selected, &view.id).expect("校验直接放入的交付包");
        assert!(verified.valid);
        assert_eq!(verified.file_path, archive.display().to_string());
        assert!(verify_usb_entry_blocking(selected, "file:../x.tgz").is_err());
        assert!(verify_usb_entry_blocking(selected, "file:notes.txt").is_err());
        #[cfg(unix)]
        assert!(verify_usb_entry_blocking(selected, "file:link.tgz").is_err());

        let manifest = MediaManifest {
            entries: vec![MediaEntry {
                id: "registered".to_string(),
                kind: "artifact".to_string(),
                file: file.to_string(),
                version: view.version.clone(),
                size_bytes: view.size_bytes,
                sha256: super::super::bundle::sha256_path(&archive).unwrap(),
                ..Default::default()
            }],
            ..Default::default()
        };
        save_manifest(Path::new(selected), &manifest).unwrap();
        let scan = scan_usb_media_blocking(selected).unwrap();
        assert_eq!(scan.entries.len(), 2);
        assert!(scan.entries.iter().any(|view| view.id == "selected:registered"));
        assert!(verify_usb_entry_blocking(selected, "selected:registered").unwrap().valid);
        assert!(verify_usb_entry_blocking(selected, &view.id).is_err());

        fs::write(Path::new(selected).join(MANIFEST_FILE), b"{").unwrap();
        let scan = scan_usb_media_blocking(selected).unwrap();
        assert_eq!(scan.entries.len(), 2);
        assert!(!scan.manifest_error.is_empty());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn local_bundle_list_only_uses_downloaded_archives() {
        let base = std::env::temp_dir().join(format!(
            "usb-bundle-list-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bundles_root = base.join("bundles");
        let source_dir = bundles_root.join("source-1");
        let unpacked = source_dir.join("1.2.3");
        fs::create_dir_all(unpacked.join("app")).unwrap();
        fs::write(
            unpacked.join("bundle.json"),
            r#"{"metadata":{"product":"demo","displayName":"已解压副本","version":"1.2.3","commit":"abcdef123456"}}"#,
        )
        .unwrap();
        fs::write(unpacked.join("app/run.sh"), b"#!/bin/sh\n").unwrap();
        let staging = base.join("staging");
        fs::create_dir_all(staging.join("app")).unwrap();
        fs::write(
            staging.join("bundle.json"),
            r#"{"metadata":{"product":"demo","displayName":"演示产品","version":"1.2.3","commit":"abcdef123456"}}"#,
        )
        .unwrap();
        fs::write(staging.join("app/run.sh"), b"#!/bin/sh\n").unwrap();
        fs::create_dir_all(bundles_root.join("local/local-1/app")).unwrap();
        fs::write(
            bundles_root.join("local/local-1/bundle.json"),
            r#"{"metadata":{"product":"demo","displayName":"手工选择","version":"9.9.9"}}"#,
        )
        .unwrap();

        let archive = source_dir.join("1.2.3.tgz");
        write_test_archive(&staging, &archive);

        let items = list_local_bundles_blocking(
            &base,
            &[("source-1".to_string(), "云效流水线".to_string())],
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].archive, archive.display().to_string());
        assert_eq!(items[0].label, "演示产品");
        assert_eq!(items[0].version, "1.2.3");
        assert_eq!(items[0].source_name, "云效流水线");
        assert_eq!(items[0].size_bytes, fs::metadata(&archive).unwrap().len());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_metadata_sidecar_takes_precedence_over_rescanning() {
        let base = std::env::temp_dir().join(format!(
            "usb-bundle-sidecar-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let source_dir = base.join("bundles/source-1");
        let staging = base.join("staging");
        fs::create_dir_all(staging.join("app")).unwrap();
        fs::write(
            staging.join("bundle.json"),
            r#"{"metadata":{"product":"demo","displayName":"原包内名称","version":"1.2.3"}}"#,
        )
        .unwrap();
        fs::write(staging.join("app/run.sh"), b"#!/bin/sh\n").unwrap();
        let archive = source_dir.join("1.2.3.tgz");
        write_test_archive(&staging, &archive);
        fs::write(
            archive.with_extension("meta.json"),
            r#"{"product":"demo","displayName":"下载时名称","version":"1.2.3","commit":"abc1234"}"#,
        )
        .unwrap();

        let items = list_local_bundles_blocking(&base, &[]).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "下载时名称");
        assert_eq!(items[0].commit, "abc1234");

        let _ = fs::remove_dir_all(&base);
    }

    fn write_test_archive(bundle_dir: &Path, archive: &Path) {
        if let Some(parent) = archive.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let file = fs::File::create(archive).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        builder
            .append_path_with_name(bundle_dir.join("bundle.json"), "bundle.json")
            .unwrap();
        builder
            .append_path_with_name(bundle_dir.join("app/run.sh"), "app/run.sh")
            .unwrap();
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap();
    }
}
